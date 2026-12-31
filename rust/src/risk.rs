//! Account-level limits. Plain code on purpose: no agent or strategy can talk its way past it.

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Most of the account that may be in stocks; the rest stays in cash.
    pub invested: f64,
    /// Most of the account in one stock.
    pub per_name: f64,
    /// A daily loss this large stops buying for the rest of the day and the whole next session.
    /// Buying happens at the open, so a same-day pause alone would stop almost nothing.
    pub daily: f64,
    /// Fall from the highest account value at which new positions are halved.
    pub cut: f64,
    /// Fall from the highest account value at which everything is sold and trading stays off.
    pub halt: f64,
}
impl Default for Limits {
    fn default() -> Self { Limits { invested: 0.70, per_name: 0.10, daily: 0.02, cut: 0.05, halt: 0.10 } }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode { Normal, Half, NoBuys, Halted }

#[derive(Clone, Debug, PartialEq)]
pub struct Guard {
    pub peak: f64,
    pub day_start: f64,
    pub paused: bool,
    pub breached: bool,
    pub halted: bool,
}

// Tolerance so that a loss of exactly the limit counts, whatever the rounding.
const EPS: f64 = 1e-9;

impl Guard {
    pub fn new(equity: f64) -> Guard { Guard { peak: equity, day_start: equity, paused: false, breached: false, halted: false } }
    pub fn new_day(&mut self, equity: f64) {
        self.paused = self.breached;
        self.breached = false;
        self.day_start = equity;
    }
    pub fn drawdown(&self, equity: f64) -> f64 { 1.0 - equity / self.peak }
    /// Record the current account value and return what is allowed now.
    pub fn update(&mut self, equity: f64, l: &Limits) -> Mode {
        self.peak = self.peak.max(equity);
        if equity / self.day_start - 1.0 <= -l.daily + EPS { self.breached = true; }
        if self.drawdown(equity) >= l.halt - EPS { self.halted = true; }
        if self.halted { Mode::Halted }
        else if self.breached || self.paused { Mode::NoBuys }
        else if self.drawdown(equity) >= l.cut - EPS { Mode::Half }
        else { Mode::Normal }
    }
    /// Money added or withdrawn is neither profit nor loss: keep the drawdown unchanged.
    pub fn cash_moved(&mut self, before: f64, amount: f64) {
        let k = (before + amount) / before;
        self.peak *= k;
        self.day_start *= k;
    }
}

/// Money to put in one new position; zero when nothing may be bought.
pub fn size(mode: Mode, equity: f64, invested: f64, want: f64, l: &Limits) -> f64 {
    let scale = match mode { Mode::Normal => 1.0, Mode::Half => 0.5, _ => return 0.0 };
    (equity * want.min(l.per_name) * scale).min(equity * l.invested - invested).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    const L: Limits = Limits { invested: 0.70, per_name: 0.10, daily: 0.02, cut: 0.05, halt: 0.10 };
    #[test]
    fn daily_loss_pauses_today_and_the_next_session_only() {
        let mut g = Guard::new(100.0);
        assert_eq!(g.update(98.1, &L), Mode::Normal);
        assert_eq!(g.update(98.0, &L), Mode::NoBuys);
        assert_eq!(g.update(99.5, &L), Mode::NoBuys); // a bounce does not lift it
        g.new_day(99.5);
        assert_eq!(g.update(99.5, &L), Mode::NoBuys);
        g.new_day(99.5);
        assert_eq!(g.update(99.5, &L), Mode::Normal);
    }
    #[test]
    fn slow_losses_halve_then_halt_for_good() {
        let mut g = Guard::new(100.0);
        for (e, m) in [(99.0, Mode::Normal), (97.5, Mode::Normal), (96.0, Mode::Normal), (95.0, Mode::Half), (93.5, Mode::Half), (92.0, Mode::Half), (90.5, Mode::Half), (90.0, Mode::Halted), (99.0, Mode::Halted)] {
            g.new_day(e);
            assert_eq!(g.update(e, &L), m, "at {e}");
        }
    }
    #[test]
    fn deposits_are_not_profit() {
        let mut g = Guard::new(100.0);
        g.update(96.0, &L);
        g.cash_moved(96.0, 96.0);
        assert!((g.drawdown(192.0) - 0.04).abs() < 1e-12);
    }
    #[test]
    fn sizes_respect_every_cap() {
        assert_eq!(size(Mode::Normal, 1000.0, 0.0, 0.25, &L), 100.0);
        assert_eq!(size(Mode::Half, 1000.0, 0.0, 0.10, &L), 50.0);
        assert!((size(Mode::Normal, 1000.0, 680.0, 0.10, &L) - 20.0).abs() < 1e-9);
        assert_eq!(size(Mode::NoBuys, 1000.0, 0.0, 0.10, &L), 0.0);
        assert_eq!(size(Mode::Normal, 1000.0, 750.0, 0.10, &L), 0.0);
    }
}
