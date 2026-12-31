//! Turns raw fills into closed trades and open positions. It does not trust the bot's own totals:
//! practice fills are removed, and a share merger that was booked as a sale is repaired.
use crate::json;
use crate::market::Costs;
use crate::sqlite::{Db, Row};
use crate::{date, Res};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Fill {
    pub code: String,
    pub buy: bool,
    pub qty: i64,
    pub px: f64,
    /// Seconds since 1970, UTC.
    pub ts: i64,
    /// Actual commission plus tax, when the broker reported it.
    pub cost: Option<f64>,
    /// Stop and target attached to a buy.
    pub levels: Option<(f64, f64)>,
    /// The bot itself sent this sell (as opposed to noticing shares had gone).
    pub by_bot: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Merge { pub code: String, pub ts: i64, pub from: i64, pub to: i64 }

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Exit { Stop, Target, Lock, Bot, Other }
impl Exit {
    pub fn label(self) -> &'static str {
        match self { Exit::Stop => "Stop", Exit::Target => "Take profit", Exit::Lock => "Profit lock", Exit::Bot => "Closed by bot", Exit::Other => "Unclear" }
    }
}

#[derive(Clone, Debug)]
pub struct Trade {
    pub code: String,
    pub qty: i64,
    pub t_in: i64,
    pub t_out: i64,
    pub px_in: f64,
    pub px_out: f64,
    pub gross: f64,
    pub cost: f64,
    pub exit: Exit,
}
impl Trade {
    pub fn net(&self) -> f64 { self.gross - self.cost }
    pub fn pct(&self) -> f64 { self.net() / (self.px_in * self.qty as f64) }
    pub fn days(&self) -> i64 { date::to_days(kst(self.t_out).0) - date::to_days(kst(self.t_in).0) }
}

#[derive(Clone, Debug)]
pub struct Lot { pub code: String, pub qty: i64, pub px: f64, pub ts: i64, unit_cost: f64, levels: Option<(f64, f64)> }

#[derive(Default, Debug)]
pub struct Book { pub trades: Vec<Trade>, pub open: Vec<Lot>, pub merges: Vec<Merge>, /// Sells with no matching buy: (code, qty).
    pub unmatched: Vec<(String, i64)> }

/// Date and `HH:MM` in Korea.
pub fn kst(ts: i64) -> (u32, String) {
    let s = ts + 9 * 3600;
    (date::from_days(s.div_euclid(86400)), format!("{:02}:{:02}", s.rem_euclid(86400) / 3600, s.rem_euclid(3600) / 60))
}

/// ISO timestamp with an offset (`+09:00` or `Z`) to seconds since 1970.
pub fn parse_ts(s: &str) -> Option<i64> {
    let day = date::to_days(date::parse(s)?);
    let t = s.get(11..19)?;
    let n = |a: usize| t.get(a..a + 2)?.parse::<i64>().ok();
    let tail = s.get(19..)?.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let off = match tail.chars().next()? {
        'Z' => 0,
        c @ ('+' | '-') => {
            let (h, m) = tail[1..].split_once(':')?;
            (h.parse::<i64>().ok()? * 3600 + m.parse::<i64>().ok()? * 60) * if c == '+' { 1 } else { -1 }
        }
        _ => return None,
    };
    Some(day * 86400 + n(0)? * 3600 + n(3)? * 60 + n(6)? - off)
}

pub struct Blotter {
    pub fills: Vec<Fill>,
    /// Practice fills that were removed, in shares bought: (code, qty).
    pub practice: Vec<(String, i64)>,
    /// Realised profit as the bot recorded it.
    pub recorded: f64,
    pub positions: BTreeMap<String, i64>,
    /// Real orders the bot marked as filled.
    pub filled: Vec<BotOrder>,
}

#[derive(Clone, Debug)]
pub struct BotOrder { pub id: String, pub code: String, pub buy: bool, pub qty: i64, pub ts: i64 }

/// Compare the bot's filled orders with the broker's. The bot confirms buys with the broker, so a buy
/// that is absent means the download is incomplete. It never confirms its own sells, so with the buys
/// all present, an absent sell means that sale did not happen.
pub fn missing<'a>(filled: &'a [BotOrder], broker: &BTreeSet<String>) -> (Vec<&'a BotOrder>, Vec<&'a BotOrder>) {
    filled.iter().filter(|o| !o.id.is_empty() && !broker.contains(&o.id)).partition(|o| o.buy)
}

pub fn read_blotter(path: &Path) -> Res<Blotter> {
    let db = Db::open(path)?;
    struct Order { code: String, buy: bool, qty: i64, px: f64, ts: i64, dry: bool, levels: Option<(f64, f64)> }
    let need = |r: &Row, k: &str| r.get(k).and_then(|v| v.num()).ok_or(format!("trade database: missing {k}"));
    let when = |r: &Row, k: &str| parse_ts(r.get(k).map_or("", |v| v.text())).ok_or(format!("trade database: bad time in {k}"));
    let text = |r: &Row, k: &str| r.get(k).map_or("", |v| v.text()).to_string();
    let mut orders = vec![];
    let mut filled = vec![];
    for r in db.table("orders")? {
        let x = json::parse(&text(&r, "extra")).unwrap_or(json::Json::Null);
        if text(&r, "status") == "FILLED" && need(&r, "dry_run")? == 0.0 {
            // Commas are stripped from ids in the saved broker file too.
            filled.push(BotOrder { id: text(&r, "order_id").replace(',', ""), code: text(&r, "symbol"), buy: text(&r, "side") == "BUY", qty: need(&r, "quantity")? as i64, ts: when(&r, "created_at")? });
        }
        orders.push(Order { code: text(&r, "symbol"), buy: text(&r, "side") == "BUY", qty: need(&r, "quantity")? as i64, px: need(&r, "price")?,
            ts: when(&r, "created_at")?, dry: need(&r, "dry_run")? != 0.0,
            levels: x.get("stop_price").num().zip(x.get("take_profit_price").num()) });
    }
    let mut rows = db.table("fills")?;
    rows.sort_by_key(|r| r["id"].num().unwrap_or(0.0) as i64);
    let mut fills = vec![];
    let mut practice: Vec<(String, i64)> = vec![];
    let mut fake: BTreeMap<String, i64> = BTreeMap::new();
    for r in rows {
        let mut f = Fill { code: text(&r, "symbol"), buy: text(&r, "side") == "BUY", qty: need(&r, "quantity")? as i64, px: need(&r, "price")?,
            ts: when(&r, "ts")?, cost: None, levels: None, by_bot: false };
        if f.qty <= 0 || f.px <= 0.0 { return Err(format!("trade database: bad fill for {}", f.code)); }
        if f.buy {
            // A practice buy is written as a fill seconds after its order, at the same size and price.
            if orders.iter().any(|o| o.dry && o.buy && o.code == f.code && o.qty == f.qty && o.px == f.px && (0..60).contains(&(f.ts - o.ts))) {
                *fake.entry(f.code.clone()).or_default() += f.qty;
                practice.push((f.code, f.qty));
                continue;
            }
            f.levels = orders.iter().filter(|o| !o.dry && o.buy && o.code == f.code && o.ts <= f.ts).max_by_key(|o| o.ts).and_then(|o| o.levels);
        } else {
            let n = fake.entry(f.code.clone()).or_default();
            let k = f.qty.min(*n);
            *n -= k;
            f.qty -= k;
            if f.qty == 0 { continue; }
            f.by_bot = orders.iter().any(|o| !o.dry && !o.buy && o.code == f.code && o.qty == f.qty && (f.ts - o.ts).abs() < 120);
        }
        fills.push(f);
    }
    let recorded = db.table("pnl_days")?.iter().filter_map(|r| r["realized"].num()).sum();
    let positions = db.table("positions")?.iter().map(|r| Ok((text(r, "symbol"), need(r, "quantity")? as i64))).collect::<Res<_>>()?;
    Ok(Blotter { fills, practice, recorded, positions, filled })
}

/// A share merger shrinks the holding, and the bot booked the missing shares as sold. The giveaway:
/// what is left is a whole fraction of the position, and the price then rises by more than KRX's
/// 30%-a-day limit allows. Ordinary trading cannot produce that.
pub fn find_merges(fills: &[Fill]) -> Vec<(usize, Merge)> {
    let mut held: BTreeMap<&str, i64> = BTreeMap::new();
    let mut out = vec![];
    for (i, f) in fills.iter().enumerate() {
        let h = held.entry(&f.code).or_default();
        if f.buy { *h += f.qty; continue; }
        let (from, to) = (*h, *h - f.qty);
        *h = to;
        if f.by_bot || to <= 0 || from % to != 0 { continue; }
        let Some(n) = fills[i + 1..].iter().find(|n| n.code == f.code) else { continue };
        let days = (date::to_days(kst(n.ts).0) - date::to_days(kst(f.ts).0) + 1) as i32;
        if n.px / f.px > 1.35f64.powi(days) { out.push((i, Merge { code: f.code.clone(), ts: f.ts, from, to })); }
    }
    out
}

fn classify(l: &Lot, f: &Fill) -> Exit {
    if f.by_bot { return Exit::Bot; }
    let Some((stop, take)) = l.levels else { return Exit::Other };
    let r = f.px / l.px;
    if f.px <= stop * 1.005 { Exit::Stop }
    else if f.px >= take * 0.99 { Exit::Target }
    else if (1.045..1.07).contains(&r) { Exit::Lock }
    else { Exit::Other }
}

/// Match sells to buys, oldest first. `merges` adjusts holdings at the time it happened.
pub fn build(fills: &[Fill], merges: &[Merge], c: &Costs) -> Book {
    let mut lots: Vec<Lot> = vec![];
    let mut book = Book { merges: merges.to_vec(), ..Default::default() };
    let mut order: Vec<&Fill> = fills.iter().collect();
    order.sort_by_key(|f| f.ts);
    let mut todo = merges.to_vec();
    todo.sort_by_key(|m| m.ts);
    let unit = |f: &Fill| f.cost.unwrap_or(f.px * f.qty as f64 * if f.buy { c.buy() } else { c.sell() }) / f.qty as f64;
    let apply = |m: &Merge, lots: &mut Vec<Lot>| {
        let k = m.from as f64 / m.to as f64;
        for l in lots.iter_mut().filter(|l| l.code == m.code) {
            l.qty = (l.qty as f64 / k).round() as i64;
            l.px *= k;
            l.unit_cost *= k;
            l.levels = l.levels.map(|(a, b)| (a * k, b * k));
        }
    };
    for f in order {
        while todo.first().is_some_and(|m| m.ts <= f.ts) { let m = todo.remove(0); apply(&m, &mut lots); }
        if f.buy {
            lots.push(Lot { code: f.code.clone(), qty: f.qty, px: f.px, ts: f.ts, unit_cost: unit(f), levels: f.levels });
            continue;
        }
        let mut left = f.qty;
        for l in lots.iter_mut().filter(|l| l.code == f.code) {
            let k = left.min(l.qty);
            if k == 0 { continue; }
            book.trades.push(Trade { code: f.code.clone(), qty: k, t_in: l.ts, t_out: f.ts, px_in: l.px, px_out: f.px,
                gross: (f.px - l.px) * k as f64, cost: (l.unit_cost + unit(f)) * k as f64, exit: classify(l, f) });
            l.qty -= k;
            left -= k;
        }
        lots.retain(|l| l.qty > 0);
        if left > 0 { book.unmatched.push((f.code.clone(), left)); }
    }
    for m in &todo { apply(m, &mut lots); }
    book.open = lots;
    book
}

/// Broker data saved by `fetch-trades`: `id,code,side,qty,price,cost,ts` and `code,name,qty,avg,last`.
pub struct Holding { pub name: String, pub qty: i64, pub last: f64 }
pub struct Broker { pub fills: Vec<Fill>, pub ids: BTreeSet<String>, pub holdings: BTreeMap<String, Holding> }
pub fn read_broker(dir: &Path) -> Res<Option<Broker>> {
    let (a, b) = (dir.join("toss_orders.csv"), dir.join("toss_holdings.csv"));
    if !a.exists() || !b.exists() { return Ok(None); }
    let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
    let bad = |l: &str| format!("broker file: bad row '{l}'");
    let mut fills = vec![];
    let mut ids = BTreeSet::new();
    for l in read(&a)?.lines() {
        let c: Vec<&str> = l.split(',').collect();
        if c.len() != 7 { return Err(bad(l)); }
        ids.insert(c[0].to_string());
        fills.push(Fill { code: c[1].into(), buy: c[2] == "BUY", qty: c[3].parse().map_err(|_| bad(l))?, px: c[4].parse().map_err(|_| bad(l))?,
            cost: c[5].parse().ok(), ts: c[6].parse().map_err(|_| bad(l))?, levels: None, by_bot: false });
    }
    let mut hold = BTreeMap::new();
    for l in read(&b)?.lines() {
        let c: Vec<&str> = l.split(',').collect();
        if c.len() != 5 { return Err(bad(l)); }
        hold.insert(c[0].to_string(), Holding { name: c[1].into(), qty: c[2].parse().map_err(|_| bad(l))?, last: c[4].parse().map_err(|_| bad(l))? });
    }
    Ok(Some(Broker { fills, ids, holdings: hold }))
}

/// Copy the bot's stop/target onto broker fills, which do not carry them.
pub fn borrow_levels(broker: &mut [Fill], bot: &[Fill]) {
    for f in broker {
        let near = |b: &&Fill| b.code == f.code && b.buy == f.buy && (b.ts - f.ts).abs() < 86400;
        if let Some(b) = bot.iter().filter(near).min_by_key(|b| (b.ts - f.ts).abs()) {
            f.levels = b.levels;
            f.by_bot = b.by_bot;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn f(code: &str, buy: bool, qty: i64, px: f64, ts: i64) -> Fill { Fill { code: code.into(), buy, qty, px, ts, cost: None, levels: None, by_bot: false } }

    #[test]
    fn times_convert() {
        assert_eq!(parse_ts("1970-01-01T09:00:00+09:00"), Some(0));
        assert_eq!(parse_ts("1970-01-02T00:00:01.123456Z"), Some(86401));
        assert_eq!(kst(parse_ts("2026-10-21T15:24:27.567120+00:00").unwrap()), (20261022, "00:24".into()));
        assert_eq!(parse_ts("2026-10-21"), None);
    }
    #[test]
    fn costs_and_partial_sells_by_hand() {
        // Buy 10 at 1,000 and 10 at 1,100; sell 15 at 1,200.
        let b = build(&[f("A", true, 10, 1000.0, 1), f("A", true, 10, 1100.0, 2), f("A", false, 15, 1200.0, 3)], &[], &Costs::Y2026);
        let g: f64 = b.trades.iter().map(|t| t.gross).sum();
        let c: f64 = b.trades.iter().map(|t| t.cost).sum();
        assert_eq!(g, 10.0 * 200.0 + 5.0 * 100.0);
        // 0.015% of 15,500 bought, 0.215% of 18,000 sold.
        assert!((c - (15500.0 * 0.00015 + 18000.0 * 0.00215)).abs() < 1e-9);
        assert_eq!((b.open[0].qty, b.open[0].px), (5, 1100.0));
    }
    #[test]
    fn merger_is_not_a_sale() {
        // 500 shares at 1,000 merge 5:1 into 100. The bot booked 400 sold at 1,020, then 100 at 4,600.
        let day = 86400;
        let raw = vec![f("A", true, 500, 1000.0, day), f("A", false, 400, 1020.0, 40 * day), f("A", false, 100, 4600.0, 40 * day + 3600)];
        let m = find_merges(&raw);
        assert_eq!(m.len(), 1);
        assert_eq!((m[0].0, m[0].1.from, m[0].1.to), (1, 500, 100));
        let kept = vec![raw[0].clone(), raw[2].clone()];
        let b = build(&kept, &[m[0].1.clone()], &Costs::Y2026);
        assert_eq!(b.trades.len(), 1);
        assert!((b.trades[0].gross - (100.0 * 4600.0 - 500.0 * 1000.0)).abs() < 1e-6);
        assert!(b.open.is_empty() && b.unmatched.is_empty());
    }
    #[test]
    fn missing_orders_are_split_by_side() {
        let o = |id: &str, buy| BotOrder { id: id.into(), code: "A".into(), buy, qty: 1, ts: 0 };
        let all = [o("1", true), o("2", true), o("3", false), o("4", false), o("", true)];
        let (b, s) = missing(&all, &["1", "3"].map(String::from).into());
        assert_eq!((b.len(), b[0].id.as_str(), s.len(), s[0].id.as_str()), (1, "2", 1, "4"));
    }
    #[test]
    fn ordinary_half_sale_is_left_alone() {
        let raw = vec![f("A", true, 100, 1000.0, 1), f("A", false, 50, 1050.0, 2), f("A", false, 50, 1200.0, 3)];
        assert!(find_merges(&raw).is_empty());
        assert_eq!(build(&[f("A", false, 5, 10.0, 1)], &[], &Costs::Y2026).unmatched, vec![("A".to_string(), 5)]);
    }
}
