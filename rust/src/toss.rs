//! Read-only Toss Securities client: investor flow, past orders and holdings.
//! Every request except the login is a GET, so nothing here can place, change or cancel an order.
use crate::date::{self, Ymd};
use crate::http::{encode, Http};
use crate::json;
use crate::Res;
use std::collections::BTreeMap;
use std::path::Path;

pub const BASE: &str = "https://openapi.tossinvest.com";

pub struct Toss { base: String, id: String, secret: String, token: Option<String>, account: Option<String>, http: Http }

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
        Ok(Toss { base: base.into(), id: f("client_id")?, secret: f("client_secret")?, token: None, account: None, http: Http::new(2.0) })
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
            let bearer = format!("Bearer {tok}");
            let mut h = vec![("Authorization", bearer.as_str()), ("Accept", "application/json")];
            if let Some(a) = &self.account { h.push(("X-Tossinvest-Account", a)); }
            let (code, body) = self.http.get(&format!("{}{path}", self.base), &h)?;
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

impl Toss {
    /// Save every filled order since `from` with its real price and fees, plus current holdings.
    pub fn fetch_trades(&mut self, dir: &Path, from: Ymd) -> Res<(usize, usize)> {
        let j = self.get("/api/v1/accounts")?;
        let list = if j.arr().is_empty() { j.get("accounts").arr() } else { j.arr() };
        let a = list.iter().find(|a| a.get("accountType").text() == Some("BROKERAGE")).or(list.first()).ok_or("Toss returned no account")?;
        self.account = Some(a.get("accountSeq").text().ok_or("account has no accountSeq")?.to_string());

        let mut rows: BTreeMap<String, String> = BTreeMap::new();
        // A partly filled order that is still open is only listed under OPEN.
        // Toss returned only the first 30 days of a longer request, without saying so. Asking a week at
        // a time stays clear of that limit.
        let (start, end) = (date::to_days(from), date::to_days(date::today_kst()));
        let mut asks: Vec<(&str, String)> = (start..=end).step_by(7)
            .map(|d| ("CLOSED", format!("&from={}&to={}", date::iso(date::from_days(d)), date::iso(date::from_days((d + 6).min(end)))))).collect();
        asks.push(("OPEN", String::new()));
        for (status, span) in asks {
            let mut cursor: Option<String> = None;
            loop {
                let c = cursor.as_ref().map(|c| format!("&cursor={}", encode(c))).unwrap_or_default();
                let j = self.get(&format!("/api/v1/orders?status={status}&limit=100{span}{c}"))?;
                let json::Json::Arr(orders) = j.get("orders") else { return Err("order history has no 'orders' list".into()) };
                for o in orders {
                    let x = o.get("execution");
                    let qty = x.get("filledQuantity").num().unwrap_or(0.0);
                    if qty <= 0.0 || o.get("currency").text().is_some_and(|c| c != "KRW") { continue; }
                    let t = |k: &str| o.get(k).text().ok_or(format!("order without {k}"));
                    let px = x.get("averageFilledPrice").num().ok_or("filled order without a price")?;
                    let ts = x.get("filledAt").text().or(o.get("orderedAt").text()).and_then(crate::pnl::parse_ts).ok_or("filled order without a time")?;
                    // Leave the cost blank, rather than zero, when Toss has not reported it.
                    let cost = x.get("commission").num().map(|c| (c + x.get("tax").num().unwrap_or(0.0)).to_string()).unwrap_or_default();
                    rows.insert(t("orderId")?.into(), format!("{},{},{},{},{px},{cost},{ts}", t("orderId")?.replace(',', ""), t("symbol")?, t("side")?, qty as i64));
                }
                let next = j.get("nextCursor").text().map(str::to_string);
                let more = *j.get("hasNext") == json::Json::Bool(true);
                if status == "OPEN" || (next.is_none() && !more) { break; }
                if next.is_none() || next == cursor { return Err("order history stopped before the last page; nothing was saved".into()); }
                if !more && *j.get("hasNext") != json::Json::Null { break; }
                cursor = next;
            }
        }
        let j = self.get("/api/v1/holdings")?;
        let json::Json::Arr(items) = j.get("items") else { return Err("holdings has no 'items' list".into()) };
        let hold: Vec<String> = items.iter().filter(|i| i.get("currency").text().map_or(true, |c| c == "KRW")).filter_map(|i| {
            let n = |k: &str| i.get(k).num();
            Some(format!("{},{},{},{},{}", i.get("symbol").text()?, i.get("name").text().unwrap_or("").replace(',', " "), n("quantity")? as i64, n("averagePurchasePrice")?, n("lastPrice")?))
        }).collect();
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        for (name, text) in [("toss_orders.csv", rows.values().cloned().collect::<Vec<_>>().join("\n")), ("toss_holdings.csv", hold.join("\n"))] {
            let tmp = dir.join(format!("{name}.tmp"));
            std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, dir.join(name))).map_err(|e| e.to_string())?;
        }
        Ok((rows.len(), hold.len()))
    }
}

/// One trading day in Korea: open and close as seconds since 1970, and the session before it.
pub struct Session { pub open: i64, pub close: i64, pub previous: Ymd, pub next: Ymd }

impl Toss {
    /// `None` on weekends and market holidays. Handles late openings such as the first day of the year.
    pub fn session(&mut self, day: Ymd) -> Res<Option<Session>> {
        let j = self.get(&format!("/api/v1/market-calendar/KR?date={}", date::iso(day)))?;
        let t = j.get("today");
        if t.get("date").text().and_then(date::parse) != Some(day) { return Err("market calendar answered for a different day".into()); }
        let r = t.get("integrated").get("regularMarket");
        if *r == json::Json::Null { return Ok(None); }
        let at = |k: &str| r.get(k).text().and_then(crate::pnl::parse_ts).ok_or(format!("market calendar has no {k}"));
        let near = |k: &str| j.get(k).get("date").text().and_then(date::parse).ok_or(format!("market calendar has no {k}"));
        Ok(Some(Session { open: at("startTime")?, close: at("endTime")?, previous: near("previousBusinessDay")?, next: near("nextBusinessDay")? }))
    }

    /// Latest prices with the time of the last trade, when Toss gives one.
    pub fn prices(&mut self, codes: &[String]) -> Res<Vec<(String, f64, Option<i64>)>> {
        let mut out = vec![];
        for c in codes.chunks(200) {
            let j = self.get(&format!("/api/v1/prices?symbols={}", encode(&c.join(","))))?;
            for r in j.arr() {
                if let (Some(s), Some(p)) = (r.get("symbol").text(), r.get("lastPrice").num().filter(|p| *p > 0.0)) {
                    out.push((s.to_string(), p, r.get("timestamp").text().and_then(crate::pnl::parse_ts)));
                }
            }
        }
        Ok(out)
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
