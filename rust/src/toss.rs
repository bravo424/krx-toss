//! Read-only Toss Securities client: investor flow. It has no account or order calls.
use crate::date::{self, Ymd};
use crate::http::{encode, Http};
use crate::json;
use crate::Res;
use std::collections::BTreeMap;
use std::path::Path;

pub const BASE: &str = "https://openapi.tossinvest.com";

pub struct Toss { base: String, id: String, secret: String, token: Option<String>, http: Http }

fn unwrap(j: &json::Json) -> &json::Json { if *j.get("result") == json::Json::Null { j } else { j.get("result") } }

impl Toss {
    /// `creds.csv`: a `client_id,client_secret` header, then one row. Same file as the Python bot.
    pub fn new(creds: &Path, base: &str) -> Res<Toss> {
        let text = std::fs::read_to_string(creds).map_err(|e| format!("cannot read credentials file: {e}"))?;
        let mut l = text.trim_start_matches('\u{feff}').lines().map(|l| l.split(',').map(str::trim).collect::<Vec<_>>());
        let (head, row) = (l.next().unwrap_or_default(), l.next().unwrap_or_default());
        let f = |n: &str| head.iter().position(|h| *h == n).and_then(|i| row.get(i)).filter(|v| !v.is_empty())
            .map(|v| v.to_string()).ok_or(format!("credentials file has no {n}"));
        // 2 requests a second stays well inside the limits shared with anything else using this key.
        Ok(Toss { base: base.into(), id: f("client_id")?, secret: f("client_secret")?, token: None, http: Http::new(2.0) })
    }

    fn login(&mut self) -> Res<String> {
        let form = format!("grant_type=client_credentials&client_id={}&client_secret={}", encode(&self.id), encode(&self.secret));
        let (code, body) = self.http.post_form(&format!("{}/oauth2/token", self.base), &form)?;
        if code == 403 { return Err("Toss refused this IP address. Allowlist it in Toss WTS > Settings > Open API.".into()); }
        if code != 200 { return Err(format!("Toss login failed: HTTP {code}")); }
        let j = json::parse(&body)?;
        let r = unwrap(&j);
        let t = r.get("access_token").text().or(r.get("accessToken").text()).ok_or("login response has no token")?;
        self.token = Some(t.to_string());
        Ok(t.to_string())
    }

    fn get(&mut self, path: &str) -> Res<json::Json> {
        for attempt in 0..2 {
            let tok = match &self.token { Some(t) => t.clone(), None => self.login()? };
            let (code, body) = self.http.get(&format!("{}{path}", self.base), &[("Authorization", &format!("Bearer {tok}")), ("Accept", "application/json")])?;
            match code {
                200 => return Ok(unwrap(&json::parse(&body)?).clone()),
                401 if attempt == 0 => self.token = None,
                403 => return Err("Toss refused this IP address or key (403).".into()),
                _ => return Err(format!("Toss {path}: HTTP {code}")),
            }
        }
        Err("Toss rejected a fresh token".into())
    }

    /// Confirmed daily net buying since `from`, oldest first.
    pub fn flow(&mut self, sym: &str, from: Ymd) -> Res<Vec<(Ymd, i64, i64)>> {
        let mut out = BTreeMap::new();
        let mut until: Option<String> = None;
        loop {
            let q = until.as_ref().map(|u| format!("&until={}", encode(u))).unwrap_or_default();
            let j = self.get(&format!("/api/v1/stocks/{}/investor-trading?count=100{q}", encode(sym)))?;
            let mut oldest = u32::MAX;
            for r in j.get("records").arr() {
                let d = r.get("date").text().and_then(date::parse).ok_or("flow record without a date")?;
                oldest = oldest.min(d);
                // `individual` stays null while the day's figures are provisional.
                if *r.get("individual") == json::Json::Null || d < from { continue; }
                let n = |k: &str| r.get(k).get("netBuyVolume").num();
                if let (Some(f), Some(i)) = (n("foreigner"), n("institution")) { out.insert(d, (f as i64, i as i64)); }
            }
            let next = j.get("nextUntil").text().map(str::to_string);
            if next.is_none() || next == until || oldest <= from || oldest == u32::MAX { break; }
            until = next;
        }
        Ok(out.into_iter().map(|(d, (f, i))| (d, f, i)).collect())
    }
}

/// Download flow for each symbol, skipping files that already exist unless `refresh`.
pub fn fetch_flow(t: &mut Toss, dir: &Path, syms: &[String], from: Ymd, refresh: bool) -> Res<()> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut failed = vec![];
    for (i, s) in syms.iter().enumerate() {
        let path = dir.join(format!("{s}.csv"));
        if path.exists() && !refresh { continue; }
        match t.flow(s, from) {
            Ok(v) => {
                let text: Vec<String> = v.iter().map(|(d, f, n)| format!("{d},{f},{n}")).collect();
                let tmp = path.with_extension("tmp");
                std::fs::write(&tmp, text.join("\n")).and_then(|_| std::fs::rename(&tmp, &path)).map_err(|e| e.to_string())?;
            }
            Err(e) if e.contains("403") || e.contains("login") || e.contains("IP address") => return Err(e),
            Err(e) => failed.push(format!("{s}: {e}")),
        }
        if (i + 1) % 25 == 0 { println!("{}/{} symbols", i + 1, syms.len()); }
    }
    println!("Flow done: {} symbols, {} failed.", syms.len(), failed.len());
    failed.iter().take(10).for_each(|f| println!("  {f}"));
    Ok(())
}
