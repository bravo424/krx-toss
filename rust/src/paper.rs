//! Paper account: real prices, pretend orders. It never talks to the broker's order system.
use crate::date::{self, Ymd};
use crate::engine::Rules;
use crate::market::Costs;
use crate::panel::Panel;
use crate::risk::{self, Guard, Limits, Mode};
use crate::Res;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

pub type Prices = BTreeMap<String, f64>;

/// `NAN` levels are switched off: comparisons with NaN are always false.
#[derive(Clone, Debug, PartialEq)]
pub struct Pos { pub code: String, pub qty: i64, pub basis: f64, pub stop: f64, pub take: f64, pub lock: f64, pub entry: Ymd, pub mark: f64,
    /// Session whose share count and price scale the numbers above use.
    pub scale: Ymd }

#[derive(Clone, Debug)]
pub struct Closed { pub day: Ymd, pub code: String, pub entry: Ymd, pub qty: i64, pub px_in: f64, pub px_out: f64, pub net: f64, pub why: &'static str }

#[derive(Clone, Debug)]
pub struct Account {
    /// The strategy this account belongs to.
    pub id: String,
    pub cash: f64,
    pub pos: Vec<Pos>,
    pub guard: Guard,
    pub day: Ymd,
    pub opened: bool,
}

pub struct Desk<'a> { pub rules: &'a Rules, pub limits: &'a Limits, pub costs: &'a Costs,
    /// Replay of daily bars: fill at the level itself, as the backtester does. Live prices fill as seen.
    pub at_level: bool }

impl Account {
    pub fn new(id: &str, capital: f64) -> Account { Account { id: id.into(), cash: capital, pos: vec![], guard: Guard::new(capital), day: 0, opened: false } }
    pub fn invested(&self) -> f64 { self.pos.iter().map(|p| p.qty as f64 * p.mark).sum() }
    pub fn equity(&self) -> f64 { self.cash + self.invested() }

    /// Begin session `day`. `p` must end at the session before it. Restarting the same day changes nothing.
    pub fn start_day(&mut self, day: Ymd, p: &Panel) {
        if self.day == day { return; }
        for q in &mut self.pos {
            let Some(s) = p.series.iter().find(|s| s.code == q.code) else { continue };
            let af = |d: Ymd| p.dates.binary_search(&d).ok().and_then(|t| s.at(t)).map(|b| b.af);
            // A split or merger since the last scale date changes the share count, not the value.
            let last = *p.dates.last().unwrap();
            if let (Some(a), Some(b)) = (af(q.scale), af(last)) {
                let k = a / b;
                if (k - 1.0).abs() > 1e-9 {
                    let whole = (q.qty as f64 / k).floor();
                    self.cash += (q.qty as f64 / k - whole) * q.mark * k; // fractions are paid in cash
                    q.qty = whole as i64;
                    for x in [&mut q.basis, &mut q.stop, &mut q.take, &mut q.lock, &mut q.mark] { *x *= k; }
                }
                q.scale = last;
            }
        }
        self.pos.retain(|q| q.qty > 0);
        self.guard.new_day(self.equity());
        self.day = day;
        self.opened = false;
    }

    fn sell(&mut self, i: usize, px: f64, why: &'static str, c: &Costs) -> Closed {
        let q = self.pos.remove(i);
        let out = px * (1.0 - c.slip(px));
        let n = q.qty as f64;
        self.cash += n * out * (1.0 - c.sell());
        Closed { day: self.day, code: q.code, entry: q.entry, qty: q.qty, px_in: q.basis, px_out: out, net: n * (out * (1.0 - c.sell()) - q.basis * (1.0 + c.buy())), why }
    }

    /// Opening trades: sell what has run its holding period, then buy from `picks`, best first.
    /// `last_close` is on today's price scale and screens out names already near the 30% limit.
    pub fn open(&mut self, px: &Prices, picks: &[(String, f64)], p: &Panel, d: &Desk) -> (Vec<Closed>, Mode) {
        if self.opened { return (vec![], self.guard.update(self.equity(), d.limits)); }
        self.opened = true;
        let mut out = vec![];
        // `p` ends yesterday, so today adds one more session.
        let held = |e: Ymd| p.dates.iter().filter(|x| **x > e).count() + 1;
        let mut i = 0;
        while i < self.pos.len() {
            match px.get(&self.pos[i].code) {
                Some(&x) if held(self.pos[i].entry) >= d.rules.hold => out.push(self.sell(i, x, "time", d.costs)),
                _ => i += 1,
            }
        }
        // Judge the limits on this morning's prices, so a bad gap blocks buying before it happens.
        let now = self.cash + self.pos.iter().map(|q| q.qty as f64 * px.get(&q.code).copied().unwrap_or(q.mark)).sum::<f64>();
        let mode = self.guard.update(now, d.limits);
        let equity = self.equity();
        for (code, close) in picks {
            if self.pos.len() >= d.rules.max_pos { break; }
            let Some(&x) = px.get(code) else { continue };
            if self.pos.iter().any(|q| &q.code == code) || x / close - 1.0 >= 0.28 { continue; }
            let budget = risk::size(mode, equity, self.invested(), d.rules.pos_pct, d.limits).min(self.cash / (1.0 + d.costs.buy()));
            // A tiny leftover position costs more in ticks than it can earn.
            if budget < equity * d.rules.pos_pct * 0.25 { break; }
            let basis = x * (1.0 + d.costs.slip(x));
            let qty = (budget / basis).floor() as i64;
            if qty < 1 { continue; }
            self.cash -= qty as f64 * basis * (1.0 + d.costs.buy());
            let lvl = |v: f64, k: f64| if v > 0.0 { basis * (1.0 + k) } else { f64::NAN };
            let r = d.rules;
            self.pos.push(Pos { code: code.clone(), qty, basis, stop: lvl(r.stop, -r.stop), take: lvl(r.take, r.take), lock: lvl(r.lock, r.lock), entry: self.day, mark: x, scale: self.day });
        }
        (out, mode)
    }

    /// React to one set of prices: stops, targets, then the account limits.
    pub fn tick(&mut self, px: &Prices, d: &Desk) -> (Vec<Closed>, Mode) {
        let mut out = vec![];
        let mut i = 0;
        while i < self.pos.len() {
            let Some(&x) = px.get(&self.pos[i].code) else { i += 1; continue };
            let q = &mut self.pos[i];
            q.mark = x;
            let (stop, take) = (q.stop, q.take);
            if x <= stop { out.push(self.sell(i, if d.at_level { stop } else { x }, "stop", d.costs)); }
            else if x >= take { out.push(self.sell(i, if d.at_level { take } else { x }, "take", d.costs)); }
            else {
                if x >= q.lock { q.stop = q.lock; q.lock = f64::NAN; }
                i += 1;
            }
        }
        let mode = self.guard.update(self.equity(), d.limits);
        if mode == Mode::Halted {
            let mut i = 0;
            while i < self.pos.len() {
                match px.get(&self.pos[i].code) { Some(&x) => out.push(self.sell(i, x, "halt", d.costs)), None => i += 1 }
            }
        }
        (out, mode)
    }

    pub fn save(&self, path: &Path) -> Res<()> {
        let g = &self.guard;
        let mut s = format!("id\t{}\ncash\t{}\npeak\t{}\nday_start\t{}\npaused\t{}\nbreached\t{}\nhalted\t{}\nday\t{}\nopened\t{}\n", self.id, self.cash, g.peak, g.day_start, g.paused, g.breached, g.halted, self.day, self.opened);
        for q in &self.pos { s += &format!("pos\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n", q.code, q.qty, q.basis, q.stop, q.take, q.lock, q.entry, q.mark, q.scale); }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, s).and_then(|_| std::fs::rename(&tmp, path)).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn load(path: &Path) -> Res<Option<Account>> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let bad = || format!("{} is damaged", path.display());
        let mut kv: BTreeMap<&str, &str> = BTreeMap::new();
        let mut pos = vec![];
        for l in text.lines() {
            let c: Vec<&str> = l.split('\t').collect();
            if c[0] == "pos" {
                if c.len() != 10 { return Err(bad()); }
                let f = |i: usize| c[i].parse::<f64>().map_err(|_| bad());
                let d = |i: usize| c[i].parse::<Ymd>().map_err(|_| bad());
                pos.push(Pos { code: c[1].into(), qty: c[2].parse().map_err(|_| bad())?, basis: f(3)?, stop: f(4)?, take: f(5)?, lock: f(6)?, entry: d(7)?, mark: f(8)?, scale: d(9)? });
            } else if c.len() == 2 { kv.insert(c[0], c[1]); } else { return Err(bad()); }
        }
        let f = |k: &str| kv.get(k).and_then(|v| v.parse::<f64>().ok()).ok_or_else(bad);
        let b = |k: &str| kv.get(k).and_then(|v| v.parse::<bool>().ok()).ok_or_else(bad);
        Ok(Some(Account { id: kv.get("id").ok_or_else(bad)?.to_string(), cash: f("cash")?, pos, day: f("day")? as Ymd, opened: b("opened")?,
            guard: Guard { peak: f("peak")?, day_start: f("day_start")?, paused: b("paused")?, breached: b("breached")?, halted: b("halted")? } }))
    }
}

/// Drop prices that cannot be a normal move from yesterday: they mean a split today or a bad feed.
pub fn plausible(px: Prices, closes: &BTreeMap<String, f64>) -> (Prices, Vec<String>) {
    let (ok, odd): (Prices, Prices) = px.into_iter().partition(|(c, x)| closes.get(c).map_or(true, |k| (x / k - 1.0).abs() <= 0.31));
    (ok, odd.into_keys().collect())
}

pub fn append(path: &Path, line: &str) -> Res<()> {
    std::fs::OpenOptions::new().create(true).append(true).open(path).and_then(|mut f| writeln!(f, "{line}")).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn describe(c: &Closed) -> String { format!("{},{},{},{},{:.2},{:.2},{:.0},{}", date::iso(c.day), c.code, date::iso(c.entry), c.qty, c.px_in, c.px_out, c.net, c.why) }
