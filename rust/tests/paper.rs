use sra_krx::{engine::{self, Rules}, factors::Signal, market::Costs, panel::*, paper::*, risk::{Limits, Mode}, synth};

const OPEN_LIMITS: Limits = Limits { invested: 1.0, per_name: 1.0, daily: 1.0, cut: 1.0, halt: 1.0 };
fn px(v: &[(&str, f64)]) -> Prices { v.iter().map(|(c, x)| (c.to_string(), *x)).collect() }
fn flat(dates: Vec<u32>, af: Vec<f64>) -> Panel {
    let bars = af.iter().map(|a| Bar { o: 1000.0, h: 1000.0, l: 1000.0, c: 1000.0, vol: 1.0, val: 1.0, af: *a, fgn: 0.0, ins: 0.0 }).collect();
    Panel { dates, series: vec![Series { code: "A".into(), name: "A".into(), market: "KOSPI".into(), start: 0, bars }] }
}

/// Feeding the paper desk the same daily bars must reproduce the backtester, trade for trade.
/// If these two disagree, passing the backtest says nothing about what will be traded.
#[test]
fn paper_desk_trades_exactly_like_the_backtest() {
    let mut p = synth::market(5, 100, 400, 0.05);
    p.series.retain(|s| s.bars.len() == 400);
    let uni = Universe { size: 80, ..Default::default() };
    let sig = Signal::parse("ret5:low").unwrap();
    let rules = Rules { lock: 0.0, max_pos: 7, pos_pct: 0.10, ..Default::default() };
    let want = engine::run(&p, &uni, &sig, &rules, &Costs::Y2026, 60, 380);
    let (c, l) = (Costs::Y2026, OPEN_LIMITS);
    let d = Desk { rules: &rules, limits: &l, costs: &c, at_level: true };
    let mut a = Account::new("x", 1e12); // large, so whole-share rounding does not matter
    let mut got = vec![];
    for t in 60..380 {
        let past = Panel { dates: p.dates[..=t].to_vec(), series: p.series.iter().map(|s| Series { code: s.code.clone(), name: s.name.clone(), market: s.market.clone(), start: 0, bars: s.bars[..=t].to_vec() }).collect() };
        let picks: Vec<(String, f64)> = sig.pick(&past, &past.universe(t, &uni), t).into_iter().map(|k| (past.series[k].code.clone(), past.series[k].bars[t].c as f64)).collect();
        let at = |f: fn(&Bar) -> f32| -> Prices { p.series.iter().map(|s| (s.code.clone(), f(&s.bars[t + 1]) as f64)).collect() };
        a.start_day(p.dates[t + 1], &past);
        got.extend(a.open(&at(|b| b.o), &picks, &past, &d).0);
        // A gap through the stop fills at the open; otherwise the stop is assumed to come before the target.
        let gap = Desk { at_level: false, ..d };
        let o = at(|b| b.o);
        let gapped: Prices = o.into_iter().filter(|(k, x)| a.pos.iter().any(|q| &q.code == k && *x <= q.stop)).collect();
        got.extend(a.tick(&gapped, &gap).0);
        for f in [|b: &Bar| b.l, |b: &Bar| b.h, |b: &Bar| b.c] { got.extend(a.tick(&at(f), &d).0); }
        let eq = want.equity[t - 60 + 1];
        if t < 379 { assert!((a.equity() / 1e12 / eq - 1.0).abs() < 1e-5, "day {t}: {} vs {eq}", a.equity() / 1e12); }
    }
    let done: Vec<_> = want.trades.iter().filter(|t| t.why != engine::Why::End).collect();
    assert!(done.len() > 300);
    assert_eq!(got.len(), done.len());
    let key = |c: &str, a: u32, b: u32| (a, b, c.to_string());
    let mut x: Vec<_> = got.iter().map(|g| key(&g.code, g.entry, g.day)).collect();
    let mut y: Vec<_> = done.iter().map(|t| key(&p.series[t.k].code, p.dates[t.t_in], p.dates[t.t_out])).collect();
    x.sort();
    y.sort();
    assert_eq!(x, y);
}

#[test]
fn seventy_percent_cap_and_restart() {
    let (r, l, c) = (Rules { max_pos: 20, pos_pct: 0.10, ..Default::default() }, Limits::default(), Costs::Y2026);
    let d = Desk { rules: &r, limits: &l, costs: &c, at_level: false };
    let p = flat(vec![20260105], vec![1.0]);
    let names: Vec<String> = (0..15).map(|i| format!("N{i}")).collect();
    let prices: Prices = names.iter().map(|n| (n.clone(), 10_000.0)).collect();
    let picks: Vec<_> = names.iter().map(|n| (n.clone(), 10_000.0)).collect();
    let mut a = Account::new("x", 3_000_000.0);
    a.start_day(20260106, &p);
    a.open(&prices, &picks, &p, &d);
    assert_eq!(a.pos.len(), 7);
    assert!(a.invested() <= 0.70 * 3_000_000.0);
    // Saving, reloading and starting the same day again must not buy twice.
    let f = std::env::temp_dir().join(format!("sra-paper-{}.txt", std::process::id()));
    a.save(&f).unwrap();
    let mut b = Account::load(&f).unwrap().unwrap();
    std::fs::remove_file(&f).unwrap();
    b.start_day(20260106, &p);
    b.open(&prices, &picks, &p, &d);
    assert_eq!((b.pos.len(), b.cash, b.guard.clone()), (7, a.cash, a.guard.clone()));
}

#[test]
fn ten_percent_drawdown_sells_everything_and_stays_off() {
    let (r, l, c) = (Rules { stop: 0.0, take: 0.0, lock: 0.0, hold: 99, ..Default::default() }, Limits::default(), Costs::Y2026);
    let d = Desk { rules: &r, limits: &l, costs: &c, at_level: false };
    let p = flat(vec![20260105], vec![1.0]);
    let mut a = Account::new("x", 1_000_000.0);
    a.pos.push(Pos { code: "A".into(), qty: 700, basis: 1000.0, stop: f64::NAN, take: f64::NAN, lock: f64::NAN, entry: 20260105, mark: 1000.0, scale: 20260105 });
    a.cash = 300_000.0;
    a.start_day(20260106, &p);
    assert_eq!(a.tick(&px(&[("A", 900.0)]), &d).1, Mode::NoBuys);
    let (sold, mode) = a.tick(&px(&[("A", 850.0)]), &d);
    assert_eq!((sold.len(), sold[0].why, mode, a.pos.len()), (1, "halt", Mode::Halted, 0));
    a.start_day(20260107, &p);
    assert!(a.open(&px(&[("A", 850.0)]), &[("A".into(), 850.0)], &p, &d).0.is_empty() && a.pos.is_empty());
}

#[test]
fn a_bad_opening_gap_blocks_buying() {
    let (r, l, c) = (Rules { stop: 0.0, hold: 99, ..Default::default() }, Limits::default(), Costs::Y2026);
    let d = Desk { rules: &r, limits: &l, costs: &c, at_level: false };
    let p = flat(vec![20260105], vec![1.0]);
    let mut a = Account::new("x", 1_000_000.0);
    a.pos.push(Pos { code: "A".into(), qty: 500, basis: 1000.0, stop: f64::NAN, take: f64::NAN, lock: f64::NAN, entry: 20260105, mark: 1000.0, scale: 20260105 });
    a.cash = 500_000.0;
    a.start_day(20260106, &p);
    let (_, mode) = a.open(&px(&[("A", 950.0), ("B", 1000.0)]), &[("B".into(), 1000.0)], &p, &d);
    assert_eq!((mode, a.pos.len()), (Mode::NoBuys, 1));
}

#[test]
fn merger_changes_shares_not_value() {
    let mut a = Account::new("x", 0.0);
    a.pos.push(Pos { code: "A".into(), qty: 502, basis: 1000.0, stop: 960.0, take: f64::NAN, lock: f64::NAN, entry: 20260105, mark: 1000.0, scale: 20260105 });
    a.start_day(20260107, &flat(vec![20260105, 20260106], vec![5.0, 1.0]));
    assert_eq!((a.pos[0].qty, a.pos[0].basis, a.pos[0].stop), (100, 5000.0, 4800.0));
    assert!((a.cash - 2000.0).abs() < 1e-6);
    let (ok, odd) = plausible(px(&[("A", 5000.0), ("B", 100.0)]), &px(&[("A", 1000.0), ("B", 100.0)]));
    assert_eq!((ok.len(), odd), (1, vec!["A".to_string()]));
}
