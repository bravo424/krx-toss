//! Exact port of the Python backtester (`krx_toss/backtest/engine.py`), kept only as a parity
//! reference: it proves the port is faithful, so a different answer from `engine.rs` comes from
//! better assumptions and not from a translation bug. Do not use its results to judge a strategy.
use crate::date::{self, Ymd};
use crate::market::tick;
use crate::Res;
use std::collections::{BTreeMap, BTreeSet};

const M: i128 = 10_000; // money is in 1/10,000 KRW
const PPM: i128 = 1_000_000;

#[derive(Clone, Copy)]
pub struct LBar { pub d: Ymd, pub o: i64, pub h: i64, pub l: i64, pub c: i64 }

#[derive(Default)]
pub struct LHist {
    pub market: String,
    pub bars: Vec<LBar>,
    pub flow: Vec<(Ymd, i64, i64)>,
    pub credit: Vec<(Ymd, i64)>,
}

#[derive(Clone)]
pub struct LParams {
    pub flow_n: usize, pub require_both: bool, pub ma: usize, pub min_20d: f64, pub max_3d: f64,
    pub credit_n: usize, pub max_credit: f64, pub kospi_skip: f64, pub rev_min: f64, pub rev_max: f64,
    pub tp: i64, pub lock: i64, pub sl: i64, pub time_stop: u32,
    pub max_pos: usize, pub pos_pct: i64, pub buffer: i64, pub risk_pct: i64, pub max_notional: i64,
    pub commission: i64, pub tax: i64, pub slip: i64,
}

impl Default for LParams {
    /// Values from `config/strategy.yaml.example`. Integers are ppm.
    fn default() -> Self {
        LParams {
            flow_n: 2, require_both: false, ma: 20, min_20d: -0.06, max_3d: 0.20, credit_n: 20, max_credit: 2.0,
            kospi_skip: -0.08, rev_min: -0.015, rev_max: -0.15, tp: 80_000, lock: 60_000, sl: 40_000, time_stop: 5,
            max_pos: 12, pos_pct: 80_000, buffer: 150_000, risk_pct: 25_000, max_notional: 5_000_000_000,
            commission: 150, tax: 2000, slip: 1,
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct LTrade { pub sym: String, pub entry: Ymd, pub exit: Ymd, pub in_px: i64, pub out_px: i64, pub qty: i64, pub pnl: i128, pub why: &'static str }

/// Round `micro` (price x 1e6) to a tick: down for buys, half-up for sells.
fn to_tick(micro: i128, buy: bool) -> i64 {
    let t = tick((micro / PPM) as i64) as i128;
    let unit = t * PPM;
    let n = if buy { micro / unit } else { (2 * micro + unit) / (2 * unit) };
    ((n * t).max(t)) as i64
}
fn offset(micro: i128, ticks: i64, buy: bool) -> i64 {
    let b = to_tick(micro, buy);
    to_tick((b + tick(b) * ticks) as i128 * PPM, buy)
}
/// notional (KRW) x ppm, rounded half-even to 1/10,000 KRW as Python's `quantize` does.
fn fee(notional: i128, ppm: i64) -> i128 {
    let n = notional * ppm as i128;
    let (q, r) = (n / 100, n % 100);
    q + if r > 50 || (r == 50 && q % 2 == 1) { 1 } else { 0 }
}

fn upto<T>(v: &[T], d: Ymd, key: impl Fn(&T) -> Ymd) -> &[T] {
    &v[..v.partition_point(|x| key(x) <= d)]
}
fn ret(b: &[LBar], n: usize) -> Option<f64> {
    (b.len() > n).then(|| b[b.len() - 1].c as f64 / b[b.len() - 1 - n].c as f64 - 1.0)
}

enum Pick { Dip(f64), Mom(i64) }

fn evaluate(h: &LHist, end: usize, day: Ymd, p: &LParams) -> Option<Pick> {
    let b = &h.bars[..end];
    let credit = upto(&h.credit, day, |x| x.0);
    let crowded = credit.len() >= 2 && {
        let hist = &credit[credit.len().saturating_sub(p.credit_n)..credit.len() - 1];
        let avg = hist.iter().map(|x| x.1 as f64).sum::<f64>() / hist.len().max(1) as f64;
        avg != 0.0 && credit[credit.len() - 1].1 as f64 / avg > p.max_credit
    };
    if let Some(r1) = ret(b, 1) {
        if r1 <= p.rev_min && r1 >= p.rev_max && !crowded {
            return Some(Pick::Dip(r1));
        }
    }
    if b.len() < p.ma + 1 || crowded {
        return None;
    }
    let last = b[b.len() - 1].c;
    let sum: i64 = b[b.len() - p.ma..].iter().map(|x| x.c).sum();
    if last * p.ma as i64 <= sum || ret(b, p.ma)? < p.min_20d || ret(b, 3)? > p.max_3d {
        return None;
    }
    let flow = upto(&h.flow, day, |x| x.0);
    if flow.is_empty() {
        return None;
    }
    let w = &flow[flow.len().saturating_sub(p.flow_n)..];
    let (f, i) = (w.iter().map(|x| x.1).sum::<i64>(), w.iter().map(|x| x.2).sum::<i64>());
    let ok = if p.require_both { f > 0 && i > 0 } else { f > 0 || i > 0 };
    ok.then_some(Pick::Mom(f + i))
}

struct Pos { sym: String, qty: i64, px: i64, d: Ymd, stop: i64, tp: i64, lock: i64, locked: bool, n: u32 }

pub fn run(hist: &BTreeMap<String, LHist>, kospi: &[(Ymd, f64)], nav0: i64, p: &LParams) -> (Vec<LTrade>, i128) {
    let kd: BTreeMap<Ymd, usize> = kospi.iter().enumerate().map(|(i, k)| (k.0, i)).collect();
    let dates: Vec<Ymd> = hist.values().flat_map(|h| h.bars.iter().map(|b| b.d)).collect::<BTreeSet<_>>()
        .into_iter().filter(|d| kd.is_empty() || kd.contains_key(d)).collect();
    let idx: BTreeMap<&str, BTreeMap<Ymd, usize>> =
        hist.iter().map(|(s, h)| (s.as_str(), h.bars.iter().enumerate().map(|(i, b)| (b.d, i)).collect())).collect();
    let mut cash = nav0 as i128 * M;
    let mut open: Vec<Pos> = vec![];
    let mut trades = vec![];

    let close = |pos: &Pos, px: i64, d: Ymd, why: &'static str, cash: &mut i128, trades: &mut Vec<LTrade>| {
        let (b, s) = (pos.px as i128 * pos.qty as i128, px as i128 * pos.qty as i128);
        let sc = fee(s, p.commission) + fee(s, p.tax);
        *cash += s * M - sc;
        trades.push(LTrade { sym: pos.sym.clone(), entry: pos.d, exit: d, in_px: pos.px, out_px: px, qty: pos.qty,
            pnl: (s - b) * M - fee(b, p.commission) - sc, why });
    };

    for w in dates.windows(2) {
        let (day, next) = (w[0], w[1]);
        let mut nav = cash;
        for q in &open {
            if let Some(&i) = idx[q.sym.as_str()].get(&day) {
                nav += hist[&q.sym].bars[i].c as i128 * q.qty as i128 * M;
            }
        }
        let mut keep = vec![];
        for mut q in open.drain(..) {
            let h = &hist[&q.sym];
            let Some(&i) = idx[q.sym.as_str()].get(&next) else { keep.push(q); continue };
            let b = h.bars[i];
            q.n += 1;
            let flow = upto(&h.flow, day, |x| x.0);
            let slipped = |px: i64| offset(px as i128 * PPM, -p.slip, false);
            let exit = if b.l <= q.stop { Some((slipped(q.stop), "stop")) }
                else if b.h >= q.tp { Some((slipped(q.tp), "take_profit")) }
                else if q.n >= p.time_stop { Some((slipped(b.o), "time_stop")) }
                else if flow.last().is_some_and(|f| f.1 < 0 && f.2 < 0) { Some((slipped(b.o), "flow_reversal")) }
                else { None };
            match exit {
                Some((px, why)) => close(&q, px, next, why, &mut cash, &mut trades),
                None => {
                    if p.lock > 0 && !q.locked && b.h >= q.lock && b.h < q.tp && q.lock < q.tp {
                        q.stop = q.lock;
                        q.locked = true;
                    }
                    keep.push(q);
                }
            }
        }
        open = keep;

        if let Some(&k) = kd.get(&day) {
            if k > 0 && kospi[k].1 / kospi[k - 1].1 - 1.0 < p.kospi_skip {
                continue;
            }
        }
        if open.len() >= p.max_pos {
            continue;
        }
        let (mut dips, mut moms) = (vec![], vec![]);
        for (s, h) in hist {
            if open.iter().any(|q| &q.sym == s) {
                continue;
            }
            let Some(&i) = idx[s.as_str()].get(&day) else { continue };
            match evaluate(h, i + 1, day, p) {
                Some(Pick::Dip(r)) => dips.push((r, s)),
                Some(Pick::Mom(f)) => moms.push((f, s)),
                None => {}
            }
        }
        dips.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)));
        moms.sort_by(|a, b| b.cmp(a));
        for s in dips.into_iter().map(|x| x.1).chain(moms.into_iter().map(|x| x.1)) {
            if open.len() >= p.max_pos {
                break;
            }
            let Some(&i) = idx[s.as_str()].get(&next) else { continue };
            let px = offset(hist[s].bars[i].o as i128 * PPM, p.slip, true);
            let stop = to_tick(px as i128 * (PPM - p.sl as i128), false);
            let per_share = if px > stop { px - stop } else { tick(px) } as i128;
            let budget = (nav * p.pos_pct as i128).min(nav * (PPM - p.buffer as i128)).min(p.max_notional as i128 * M * PPM);
            let qty = (nav * p.risk_pct as i128 / (per_share * M * PPM)).min(budget / (px as i128 * M * PPM)) as i64;
            if nav <= 0 || qty <= 0 {
                continue;
            }
            let n = px as i128 * qty as i128;
            if cash < n * M + fee(n, p.commission) {
                continue;
            }
            cash -= n * M + fee(n, p.commission);
            open.push(Pos { sym: s.clone(), qty, px, d: next, stop, n: 0, locked: false,
                tp: to_tick(px as i128 * (PPM + p.tp as i128), false), lock: to_tick(px as i128 * (PPM + p.lock as i128), false) });
        }
    }
    if let Some(&last) = dates.last() {
        for q in &open {
            if let Some(&i) = idx[q.sym.as_str()].get(&last) {
                close(q, offset(hist[&q.sym].bars[i].c as i128 * PPM, -p.slip, false), last, "eod_liquidate", &mut cash, &mut trades);
            }
        }
    }
    (trades, cash)
}

/// Reads the fixture files written by `tools/parity.py`.
pub fn load(dir: &std::path::Path) -> Res<(BTreeMap<String, LHist>, Vec<(Ymd, f64)>)> {
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).map_err(|e| format!("{f}: {e}"));
    let int = |s: &str| s.parse::<i64>().map_err(|e| format!("{s}: {e}"));
    let day = |s: &str| date::parse(s).ok_or(format!("bad date {s}"));
    let mut m: BTreeMap<String, LHist> = BTreeMap::new();
    for l in read("bars.csv")?.lines() {
        let c: Vec<&str> = l.split(',').collect();
        let h = m.entry(c[0].into()).or_default();
        h.market = c[1].into();
        h.bars.push(LBar { d: day(c[2])?, o: int(c[3])?, h: int(c[4])?, l: int(c[5])?, c: int(c[6])? });
    }
    for l in read("flow.csv")?.lines() {
        let c: Vec<&str> = l.split(',').collect();
        m.entry(c[0].into()).or_default().flow.push((day(c[1])?, int(c[2])?, int(c[3])?));
    }
    for l in read("credit.csv")?.lines() {
        let c: Vec<&str> = l.split(',').collect();
        m.entry(c[0].into()).or_default().credit.push((day(c[1])?, int(c[2])?));
    }
    let mut k = vec![];
    for l in read("kospi.csv")?.lines() {
        let (d, c) = l.split_once(',').ok_or("bad kospi row")?;
        k.push((day(d)?, c.parse().map_err(|_| "bad kospi close")?));
    }
    Ok((m, k))
}
