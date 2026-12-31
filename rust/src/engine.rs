//! Portfolio simulator with deliberately pessimistic fills. Differences from the Python engine:
//!  * the universe is rebuilt every day from data known that day, and includes delisted names
//!  * stops are live from the entry session (same-day exits are common)
//!  * a gap through the stop fills at the open, not at the stop price
//!  * halted and limit-up names cannot be bought; a position that is delisted takes a haircut
//!  * splits and mergers are handled through the adjustment factor
use crate::factors::Signal;
use crate::market::Costs;
use crate::panel::{Panel, Universe};
use crate::stats;

#[derive(Clone, Copy)]
pub struct Rules {
    /// 0 disables the stop, target or lock.
    pub stop: f64, pub take: f64, pub lock: f64,
    pub hold: usize,
    pub max_pos: usize,
    pub pos_pct: f64,
    pub delist_haircut: f64,
}
impl Default for Rules {
    fn default() -> Self { Rules { stop: 0.04, take: 0.08, lock: 0.06, hold: 5, max_pos: 12, pos_pct: 0.08, delist_haircut: 0.5 } }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Why { Stop, Take, Time, Delisted, End }

pub struct Trade { pub k: usize, pub t_in: usize, pub t_out: usize, pub net: f64, pub why: Why }

pub struct Outcome {
    pub trades: Vec<Trade>,
    /// Daily portfolio returns, one per session after the first.
    pub daily: Vec<f64>,
    pub equity: Vec<f64>,
}

impl Outcome {
    pub fn total(&self) -> f64 { self.equity.last().unwrap_or(&1.0) - 1.0 }
    pub fn win_rate(&self) -> f64 {
        self.trades.iter().filter(|t| t.net > 0.0).count() as f64 / self.trades.len().max(1) as f64
    }
    pub fn mean_trade(&self) -> f64 { stats::mean(&self.trades.iter().map(|t| t.net).collect::<Vec<_>>()) }
}

/// `basis` is the split-adjusted entry price; `units` is money invested at entry.
struct Pos { k: usize, units: f64, basis: f64, stop: f64, take: f64, lock: f64, t_in: usize, mark: f64 }

pub fn run(p: &Panel, uni: &Universe, sig: &Signal, r: &Rules, c: &Costs, from: usize, to: usize) -> Outcome {
    let mut cash = 1.0f64;
    let mut open: Vec<Pos> = vec![];
    let mut out = Outcome { trades: vec![], daily: vec![], equity: vec![1.0] };

    // `px` is an adjusted price, `af` turns it back into a raw price for tick-based slippage.
    let sell = |q: &Pos, px: f64, af: f64, t: usize, why: Why, cash: &mut f64, out: &mut Outcome| {
        let got = px / q.basis * (1.0 - c.slip(px / af)) * (1.0 - c.sell());
        *cash += q.units * got;
        out.trades.push(Trade { k: q.k, t_in: q.t_in, t_out: t, net: got / (1.0 + c.buy()) - 1.0, why });
    };

    for t in from..to {
        let n = t + 1; // decide at the close of t, trade in session n
        // Sell whatever has run its holding period at the open.
        let mut keep = vec![];
        for q in open.drain(..) {
            match p.series[q.k].at(n) {
                Some(b) if b.traded() && n - q.t_in >= r.hold => sell(&q, b.ao(), b.af, n, Why::Time, &mut cash, &mut out),
                _ if n > p.series[q.k].last_t() => {
                    let af = p.series[q.k].bars.last().map_or(1.0, |b| b.af);
                    sell(&q, q.mark * (1.0 - r.delist_haircut), af, n, Why::Delisted, &mut cash, &mut out)
                }
                _ => keep.push(q),
            }
        }
        open = keep;

        // Buy at the same open, ranked on information from t only.
        if open.len() < r.max_pos {
            let nav = cash + open.iter().map(|q| q.units * q.mark / q.basis).sum::<f64>();
            for k in sig.pick(p, &p.universe(t, uni), t) {
                if open.len() >= r.max_pos { break; }
                if open.iter().any(|q| q.k == k) || !p.buyable(k, n) { continue; }
                let b = p.series[k].at(n).unwrap();
                let units = (nav * r.pos_pct).min(cash / (1.0 + c.buy()));
                if units < nav * r.pos_pct * 0.5 { break; }
                cash -= units * (1.0 + c.buy());
                let basis = b.ao() * (1.0 + c.slip(b.o as f64));
                let lvl = |x: f64, off: f64| if x > 0.0 { basis * (1.0 + off) } else { f64::NAN };
                open.push(Pos { k, units, basis, t_in: n, mark: b.ao(),
                    stop: lvl(r.stop, -r.stop), take: lvl(r.take, r.take), lock: lvl(r.lock, r.lock) });
            }
        }

        // Intraday exits, entry session included. If both levels trade, assume the stop came first.
        // Comparisons with NaN are false, so disabled levels never trigger.
        let mut keep = vec![];
        for mut q in open.drain(..) {
            let Some(b) = p.series[q.k].at(n).filter(|b| b.traded()) else { keep.push(q); continue };
            if b.al() <= q.stop {
                sell(&q, q.stop.min(b.ao()), b.af, n, Why::Stop, &mut cash, &mut out);
            } else if b.ah() >= q.take {
                sell(&q, q.take, b.af, n, Why::Take, &mut cash, &mut out);
            } else {
                if b.ah() >= q.lock { q.stop = q.lock; }
                q.mark = b.ac();
                keep.push(q);
            }
        }
        open = keep;
        let nav = cash + open.iter().map(|q| q.units * q.mark / q.basis).sum::<f64>();
        out.daily.push(nav / out.equity.last().unwrap() - 1.0);
        out.equity.push(nav);
    }
    for q in &open {
        let af = p.series[q.k].at(to).map_or(1.0, |b| b.af);
        sell(q, q.mark, af, to, Why::End, &mut cash, &mut out);
    }
    if !open.is_empty() {
        let prev = out.equity[out.equity.len() - 2];
        *out.equity.last_mut().unwrap() = cash;
        *out.daily.last_mut().unwrap() = cash / prev - 1.0;
    }
    out
}

/// Equal-weight daily return of the universe: the bar a long-only strategy has to beat.
pub fn benchmark(p: &Panel, uni: &Universe, from: usize, to: usize) -> Vec<f64> {
    (from..to).map(|t| {
        let r: Vec<f64> = p.universe(t, uni).into_iter()
            .filter_map(|k| Some(p.series[k].at(t + 1)?.ac() / p.series[k].at(t)?.ac() - 1.0)).collect();
        stats::mean(&r)
    }).collect()
}

pub struct Verdict { pub checks: Vec<(String, bool)> }
impl Verdict {
    pub fn pass(&self) -> bool { self.checks.iter().all(|c| c.1) }
}

/// Every check must hold. Beating a losing baseline is not on the list, on purpose.
pub fn gate(o: &Outcome, doubled: &Outcome, bench: &[f64], trials: usize, trial_var: f64) -> Verdict {
    let ex: Vec<f64> = o.daily.iter().zip(bench).map(|(a, b)| a - b).collect();
    let half = o.daily.len() / 2;
    let (a, b) = (stats::mean(&o.daily[..half]), stats::mean(&o.daily[half..]));
    let dsr = stats::deflated_sharpe(&o.daily, trials, trial_var);
    let t = stats::nw_t(&o.daily, 5);
    Verdict { checks: vec![
        (format!("makes money after costs ({:+.1}%)", o.total() * 100.0), o.total() > 0.0),
        (format!("at least 100 trades ({})", o.trades.len()), o.trades.len() >= 100),
        (format!("t-stat of daily return >= 3 ({t:.2})"), t >= 3.0),
        (format!("deflated Sharpe >= 0.95 after {trials} trials ({dsr:.3})"), dsr >= 0.95),
        (format!("beats equal-weight universe ({:+.1} bp/day)", stats::mean(&ex) * 1e4), stats::mean(&ex) > 0.0),
        (format!("still positive at double costs ({:+.1}%)", doubled.total() * 100.0), doubled.total() > 0.0),
        (format!("positive in both halves ({:+.1}, {:+.1} bp/day)", a * 1e4, b * 1e4), a > 0.0 && b > 0.0),
    ] }
}
