//! Candidate signals and the cross-sectional test that ranks them.
use crate::market::Costs;
use crate::panel::{Panel, Series, Universe};
use crate::stats;

pub const FACTORS: &[(&str, &str)] = &[
    ("ret1", "1-day return"),
    ("ret5", "5-day return"),
    ("ret20", "20-day return"),
    ("ret60x5", "60-day return, skipping the last 5"),
    ("fgn2", "2-day foreign net buying / average volume"),
    ("fgn20", "20-day foreign net buying / average volume"),
    ("ins2", "2-day institution net buying / average volume"),
    ("ins20", "20-day institution net buying / average volume"),
    ("vol20", "20-day volatility"),
    ("volshock", "today's volume / 20-day average"),
    ("overnight20", "20-day sum of overnight returns"),
    ("intraday20", "20-day sum of intraday returns"),
    ("max20", "largest daily gain in 20 days"),
    ("illiq20", "price impact per KRW traded"),
];
pub const HORIZONS: &[usize] = &[1, 5, 20];

/// Factor value at the close of session `t`, from data up to and including `t`.
/// Investor flow for `t` is only confirmed that evening, so signals must be computed after ~18:00 KST.
pub fn value(name: &str, s: &Series, t: usize) -> Option<f64> {
    let i = t.checked_sub(s.start)?;
    if i < 60 || i >= s.bars.len() { return None; }
    let b = &s.bars[..=i];
    if b[i - 60..].iter().any(|x| !x.present()) { return None; }
    let ret = |a: usize, z: usize| b[i - z].ac() / b[i - a].ac() - 1.0;
    let w = &b[i - 19..=i];
    let day = |j: usize| b[j].ac() / b[j - 1].ac() - 1.0;
    // Flow and volume are share counts; dividing by `af` puts them on one split-adjusted scale.
    let adv = w.iter().map(|x| x.vol as f64 / x.af).sum::<f64>() / 20.0;
    let flow = |n: usize, f: fn(&crate::panel::Bar) -> f32| {
        (adv > 0.0).then(|| b[i + 1 - n..=i].iter().map(|x| f(x) as f64 / x.af).sum::<f64>() / adv)
    };
    let v = match name {
        "ret1" => ret(1, 0),
        "ret5" => ret(5, 0),
        "ret20" => ret(20, 0),
        "ret60x5" => ret(60, 5),
        "fgn2" => flow(2, |x| x.fgn)?,
        "fgn20" => flow(20, |x| x.fgn)?,
        "ins2" => flow(2, |x| x.ins)?,
        "ins20" => flow(20, |x| x.ins)?,
        "vol20" => stats::sd(&(i - 19..=i).map(day).collect::<Vec<_>>()),
        "volshock" => b[i].vol as f64 / b[i].af / adv,
        "overnight20" => (i - 19..=i).filter(|&j| b[j].traded()).map(|j| b[j].ao() / b[j - 1].ac() - 1.0).sum(),
        "intraday20" => w.iter().filter(|x| x.traded()).map(|x| x.ac() / x.ao() - 1.0).sum(),
        "max20" => (i - 19..=i).map(day).fold(f64::MIN, f64::max),
        "illiq20" => (i - 19..=i).filter(|&j| b[j].val > 0.0).map(|j| day(j).abs() / b[j].val as f64).sum::<f64>() * 1e9,
        _ => return None,
    };
    v.is_finite().then_some(v)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Signal {
    /// The Python bot's rules: dips first (largest fall), then flow-confirmed momentum.
    Bot, BotDip, BotMomentum,
    /// Buy the names ranked highest (`high`) or lowest on one factor.
    Factor { name: String, high: bool },
}

impl Signal {
    /// `bot`, `bot-dip`, `bot-momentum`, or a factor such as `ret5:low`.
    pub fn parse(s: &str) -> Result<Signal, String> {
        Ok(match s {
            "bot" => Signal::Bot,
            "bot-dip" => Signal::BotDip,
            "bot-momentum" => Signal::BotMomentum,
            _ => {
                let (n, d) = s.split_once(':').ok_or(format!("unknown signal '{s}'; try bot, bot-dip, bot-momentum or ret5:low"))?;
                if !FACTORS.iter().any(|f| f.0 == n) || !matches!(d, "high" | "low") {
                    return Err(format!("unknown factor '{s}'"));
                }
                Signal::Factor { name: n.into(), high: d == "high" }
            }
        })
    }

    /// Names to buy, best first.
    pub fn pick(&self, p: &Panel, uni: &[usize], t: usize) -> Vec<usize> {
        let mut dips = vec![];
        let mut rest = vec![];
        for &k in uni {
            let s = &p.series[k];
            match self {
                Signal::Factor { name, high } => {
                    if let Some(v) = value(name, s, t) { rest.push((if *high { -v } else { v }, k)); }
                }
                _ => {
                    let Some(r1) = value("ret1", s, t) else { continue };
                    let dip = (-0.15..=-0.015).contains(&r1);
                    if dip && *self != Signal::BotMomentum { dips.push((r1, k)); continue; }
                    if dip || *self == Signal::BotDip { continue; }
                    let i = t - s.start;
                    let w = &s.bars[i - 19..=i];
                    let ma = w.iter().map(|b| b.ac()).sum::<f64>() / 20.0;
                    let r3 = s.bars[i].ac() / s.bars[i - 3].ac() - 1.0;
                    let net = |f: fn(&crate::panel::Bar) -> f32| (f(&s.bars[i]) + f(&s.bars[i - 1])) as f64;
                    let (f, n) = (net(|b| b.fgn), net(|b| b.ins));
                    if s.bars[i].ac() > ma && value("ret20", s, t).is_some_and(|r| r >= -0.06) && r3 <= 0.20 && (f > 0.0 || n > 0.0) {
                        rest.push((-(f + n), k));
                    }
                }
            }
        }
        let by = |a: &(f64, usize), b: &(f64, usize)| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1));
        dips.sort_by(by);
        rest.sort_by(by);
        dips.into_iter().chain(rest).map(|x| x.1).collect()
    }
}

pub struct FactorResult {
    pub name: String,
    pub horizon: usize,
    pub high: bool,
    pub days: usize,
    /// Mean daily rank correlation with the following return.
    pub ic: f64,
    /// Best fifth minus universe, per holding period, before costs.
    pub excess: f64,
    pub t: f64,
    /// The same after a full round trip in every holding period.
    pub net_excess: f64,
    pub net_t: f64,
    /// Per-day Sharpe of the net excess, for the trial ledger.
    pub sr: f64,
}

/// Buy at the open after `t`, sell at the open `h` sessions later. Holdings that disappear lose half.
fn forward(p: &Panel, k: usize, t: usize, h: usize) -> Option<f64> {
    if !p.buyable(k, t + 1) { return None; }
    let s = &p.series[k];
    let buy = s.at(t + 1)?.ao();
    let x = t + 1 + h;
    if x > s.last_t() { return Some(s.bars.last()?.ac() * 0.5 / buy - 1.0); }
    let b = s.at(x)?;
    Some(if b.traded() { b.ao() } else { b.ac() } / buy - 1.0)
}

/// Test every factor, horizon and direction on sessions `from..to`. No return after `to` is used.
pub fn scan(p: &Panel, uni: &Universe, c: &Costs, from: usize, to: usize) -> Vec<FactorResult> {
    let nf = FACTORS.len();
    // [factor][horizon] -> (ic, high excess, high cost, low excess, low cost) per day
    let mut acc: Vec<Vec<[f64; 5]>> = vec![vec![]; nf * HORIZONS.len()];
    for t in from..to {
        let u = p.universe(t, uni);
        if u.len() < 20 { continue; }
        let vals: Vec<Vec<Option<f64>>> = FACTORS.iter().map(|f| u.iter().map(|&k| value(f.0, &p.series[k], t)).collect()).collect();
        for (hi, &h) in HORIZONS.iter().enumerate() {
            if t + 1 + h > to { continue; }
            let fwd: Vec<Option<f64>> = u.iter().map(|&k| forward(p, k, t, h)).collect();
            for (fi, col) in vals.iter().enumerate() {
                let (mut x, mut y, mut cost) = (vec![], vec![], vec![]);
                for j in 0..u.len() {
                    if let (Some(v), Some(r)) = (col[j], fwd[j]) {
                        x.push(v);
                        y.push(r);
                        cost.push(c.round_trip(p.series[u[j]].at(t).unwrap().c as f64));
                    }
                }
                if x.len() < 20 { continue; }
                let rx = stats::ranks(&x);
                let q = x.len() / 5;
                let mut ix: Vec<usize> = (0..x.len()).collect();
                ix.sort_by(|&a, &b| rx[a].total_cmp(&rx[b]).then(a.cmp(&b)));
                let all = stats::mean(&y);
                let avg = |g: &[usize], z: &[f64]| g.iter().map(|&j| z[j]).sum::<f64>() / g.len() as f64;
                let (lo, up) = (&ix[..q], &ix[ix.len() - q..]);
                acc[fi * HORIZONS.len() + hi].push([
                    stats::corr(&rx, &stats::ranks(&y)), avg(up, &y) - all, avg(up, &cost), avg(lo, &y) - all, avg(lo, &cost),
                ]);
            }
        }
    }
    let mut out = vec![];
    for (fi, f) in FACTORS.iter().enumerate() {
        for (hi, &h) in HORIZONS.iter().enumerate() {
            let a = &acc[fi * HORIZONS.len() + hi];
            if a.len() < 60 { continue; }
            let ic = stats::mean(&a.iter().map(|r| r[0]).collect::<Vec<_>>());
            for high in [true, false] {
                let o = if high { 1 } else { 3 };
                let g: Vec<f64> = a.iter().map(|r| r[o]).collect();
                let n: Vec<f64> = a.iter().map(|r| r[o] - r[o + 1]).collect();
                let s = stats::sd(&n);
                out.push(FactorResult {
                    name: f.0.into(), horizon: h, high, days: a.len(), ic: if high { ic } else { -ic },
                    excess: stats::mean(&g), t: stats::nw_t(&g, h - 1),
                    net_excess: stats::mean(&n), net_t: stats::nw_t(&n, h - 1),
                    sr: if s > 0.0 { stats::mean(&n) / s / (h as f64).sqrt() } else { 0.0 },
                });
            }
        }
    }
    out.sort_by(|a, b| b.net_t.total_cmp(&a.net_t));
    out
}

/// One-sided t-stat needed so that `n` tests of worthless factors pass one only 5% of the time.
pub fn hurdle(n: usize) -> f64 {
    stats::inv_cdf(1.0 - 0.05 / n.max(1) as f64)
}
