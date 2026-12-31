//! Official KRX Open API collector. One call returns every listed stock for one date, so the
//! history contains names that were later delisted. Files are written once and never refetched.
use crate::date::{self, Ymd};
use crate::http::Http;
use crate::json;
use crate::panel::{Bar, Panel, Series};
use crate::Res;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

pub const BASE: &str = "https://data-dbg.krx.co.kr/svc/apis";
const BOARDS: [(&str, &str); 2] = [("KOSPI", "sto/stk_bydd_trd"), ("KOSDAQ", "sto/ksq_bydd_trd")];

fn short_code(c: &str) -> &str { if c.len() == 12 && c.is_ascii() { &c[3..9] } else { c } }

/// API payload -> CSV rows `code,market,name,open,high,low,close,change,volume,value,shares`.
pub fn to_rows(market: &str, body: &str) -> Res<Vec<String>> {
    let j = json::parse(body)?;
    if !matches!(j.get("OutBlock_1"), json::Json::Arr(_)) { return Err("response has no OutBlock_1".into()); }
    let mut out = vec![];
    for r in j.get("OutBlock_1").arr() {
        let n = |k: &str| r.get(k).num().unwrap_or(0.0);
        let code = short_code(r.get("ISU_CD").text().ok_or("row without ISU_CD")?.trim());
        if n("TDD_CLSPRC") <= 0.0 { continue; }
        out.push(format!("{code},{market},{},{},{},{},{},{},{},{},{}", r.get("ISU_NM").text().unwrap_or("").replace([',', '\n', '\r'], " "),
            n("TDD_OPNPRC"), n("TDD_HGPRC"), n("TDD_LWPRC"), n("TDD_CLSPRC"), n("CMPPREVDD_PRC"), n("ACC_TRDVOL"), n("ACC_TRDVAL"), n("LIST_SHRS")));
    }
    Ok(out)
}

pub fn fetch(dir: &Path, base: &str, key: &str, from: Ymd, to: Ymd, max_calls: usize) -> Res<()> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut http = Http::new(4.0);
    let (mut calls, mut saved) = (0, 0);
    let (a, z) = (date::to_days(from), date::to_days(to.min(date::from_days(date::to_days(date::today_kst()) - 1))));
    for n in a..=z {
        let d = date::from_days(n);
        let path = dir.join(format!("{d}.csv"));
        if date::is_weekend(d) || path.exists() { continue; }
        if calls + 2 > max_calls {
            println!("Stopped at {d}: reached {max_calls} calls. KRX allows 10,000 a day; run the same command again tomorrow.");
            return Ok(());
        }
        let mut rows = vec![];
        let mut empty = 0;
        for (m, ep) in BOARDS {
            calls += 1;
            let (code, body) = http.get(&format!("{base}/{ep}?basDd={d}"), &[("AUTH_KEY", key), ("Accept", "application/json")])?;
            if code == 401 || code == 403 {
                return Err(format!("KRX refused {ep} ({code}). The key needs a separate approved application (API 이용신청) for each service."));
            }
            if code != 200 { return Err(format!("KRX {ep} {d}: HTTP {code}")); }
            let r = to_rows(m, &body).map_err(|e| format!("KRX {ep} {d}: {e}"))?;
            if r.is_empty() { empty += 1; }
            rows.extend(r);
        }
        if empty == 1 { return Err(format!("{d}: one board is empty and the other is not; not saving a partial day")); }
        // An empty recent day may simply not be published yet. Older ones are holidays.
        if empty == 2 && date::to_days(date::today_kst()) - n < 5 { continue; }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, rows.join("\n")).and_then(|_| std::fs::rename(&tmp, &path)).map_err(|e| e.to_string())?;
        saved += 1;
        if saved % 50 == 0 { println!("{d}  {} names  ({calls} calls)", rows.len()); }
    }
    println!("Done: {saved} new days, {calls} calls.");
    Ok(())
}

/// Build the panel. KRX quotes each day's change against an exchange-adjusted base price, so
/// `(close - change) / previous close` differs from 1 exactly when there was a split, merger or
/// rights issue. Chaining those ratios gives the adjustment factor.
pub fn load(dir: &Path, flow_dir: Option<&Path>) -> Res<Panel> {
    let mut files: Vec<(Ymd, std::path::PathBuf)> = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}. Run fetch-krx first.", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "csv"))
        .filter_map(|p| Some((date::parse(p.file_stem()?.to_str()?)?, p))).collect();
    files.sort();
    let mut dates = vec![];
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut series: Vec<Series> = vec![];
    let mut steps: Vec<Vec<f64>> = vec![];
    for (d, p) in files {
        let text = std::fs::read_to_string(&p).map_err(|e| e.to_string())?;
        if text.is_empty() { continue; }
        let t = dates.len();
        dates.push(d);
        for l in text.lines() {
            let c: Vec<&str> = l.split(',').collect();
            if c.len() != 11 { return Err(format!("{}: bad row '{l}'", p.display())); }
            let n = |i: usize| c[i].parse::<f64>().map_err(|_| format!("{}: bad number '{}'", p.display(), c[i]));
            let (o, h, lo, cl, chg, vol) = (n(3)?, n(4)?, n(5)?, n(6)?, n(7)?, n(8)?);
            let k = *at.entry(c[0].to_string()).or_insert_with(|| {
                series.push(Series { code: c[0].into(), name: String::new(), market: String::new(), start: t, bars: vec![] });
                steps.push(vec![]);
                series.len() - 1
            });
            let s = &mut series[k];
            s.market = c[1].into();
            s.name = c[2].into();
            while s.start + s.bars.len() < t { s.bars.push(Bar::NONE); steps[k].push(1.0); }
            let prev = s.bars.iter().rev().find(|b| b.present()).map(|b| b.c as f64);
            let step = match prev { Some(p) if cl - chg > 0.0 => (cl - chg) / p, _ => 1.0 };
            steps[k].push(if (step - 1.0).abs() < 1e-6 { 1.0 } else { step });
            // Halted names are published with zero open/high/low.
            let halted = o <= 0.0 || vol <= 0.0;
            let f = |x: f64| if halted { cl as f32 } else { x as f32 };
            s.bars.push(Bar { o: f(o), h: f(h), l: f(lo), c: cl as f32, vol: if halted { 0.0 } else { vol as f32 }, val: n(9)? as f32, af: 1.0, fgn: f32::NAN, ins: f32::NAN });
        }
    }
    if dates.is_empty() { return Err("no market data found; run fetch-krx first".into()); }
    for (s, st) in series.iter_mut().zip(&steps) {
        let mut af = 1.0;
        for i in (0..s.bars.len()).rev() {
            s.bars[i].af = af;
            af *= st[i];
        }
    }
    if let Some(fd) = flow_dir.filter(|d| d.exists()) {
        let ix: BTreeMap<Ymd, usize> = dates.iter().enumerate().map(|(i, d)| (*d, i)).collect();
        for s in &mut series {
            let Ok(text) = std::fs::read_to_string(fd.join(format!("{}.csv", s.code))) else { continue };
            for l in text.lines() {
                let c: Vec<&str> = l.split(',').collect();
                let (Some(d), 3) = (c.first().and_then(|x| date::parse(x)), c.len()) else { return Err(format!("flow {}: bad row '{l}'", s.code)) };
                if let Some(b) = ix.get(&d).and_then(|t| t.checked_sub(s.start)).and_then(|i| s.bars.get_mut(i)) {
                    b.fgn = c[1].parse().map_err(|_| "bad flow")?;
                    b.ins = c[2].parse().map_err(|_| "bad flow")?;
                }
            }
        }
    }
    Ok(Panel { dates, series })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_is_adjusted_and_delisted_name_is_kept() {
        let dir = std::env::temp_dir().join(format!("sra-krx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 000010 merges 5:1 on day 2: previous close 1000, base price 5000, close 5100 (+100).
        let day = |d: &str, rows: &str| std::fs::write(dir.join(format!("{d}.csv")), rows).unwrap();
        day("20260105", "000010,KOSPI,A,1000,1010,990,1000,0,500,500000,1\n000020,KOSPI,B,10,10,10,10,0,5,50,1");
        day("20260106", "000010,KOSPI,A,5000,5200,4900,5100,100,100,510000,1");
        day("20260107", "");
        day("20260108", "000010,KOSPI,A,0,0,0,5100,0,0,0,1");
        let p = load(&dir, None).unwrap();
        assert_eq!(p.dates, vec![20260105, 20260106, 20260108]);
        let s = &p.series[0];
        assert!((s.bars[0].ac() - 5000.0).abs() < 1e-6);
        assert!((s.bars[1].ac() / s.bars[0].ac() - 1.02).abs() < 1e-9);
        assert!(!s.bars[2].traded() && s.bars[2].present());
        assert_eq!(p.series[1].last_t(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn reads_official_field_names() {
        let b = r#"{"OutBlock_1":[{"BAS_DD":"20260102","ISU_CD":"005930","ISU_NM":"삼성전자","MKT_NM":"KOSPI","TDD_CLSPRC":"72,000","CMPPREVDD_PRC":"-500","TDD_OPNPRC":"72500","TDD_HGPRC":"73000","TDD_LWPRC":"71800","ACC_TRDVOL":"100","ACC_TRDVAL":"7200000","LIST_SHRS":"5"},{"ISU_CD":"000001","TDD_CLSPRC":""}]}"#;
        assert_eq!(to_rows("KOSPI", b).unwrap(), vec!["005930,KOSPI,삼성전자,72500,73000,71800,72000,-500,100,7200000,5"]);
        assert!(to_rows("KOSPI", r#"{"error":"x"}"#).is_err());
        assert_eq!(short_code("KR7005930003"), "005930");
    }
}
