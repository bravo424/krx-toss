use sra_krx::{engine::*, factors::{self, Signal}, market::Costs, panel::*, synth};
const FREE: Costs = Costs { commission_ppm: 0, sell_tax_ppm: 0, slippage_ticks: 0 };
fn uni() -> Universe { Universe { size: 120, ..Default::default() } }

/// One name, flat at 10,000 for 70 sessions, then the given (open, high, low, close) bars.
fn one(tail: &[[f32; 4]]) -> Panel {
    let mk = |b: &[f32; 4]| Bar { o: b[0], h: b[1], l: b[2], c: b[3], vol: 1e5, val: 1e9, ..Bar::NONE };
    let mut bars = vec![mk(&[10000.0; 4]); 70];
    bars.extend(tail.iter().map(mk));
    Panel { dates: (0..bars.len()).map(|i| sra_krx::date::from_days(18000 + i as i64)).collect(),
        series: vec![Series { code: "000010".into(), name: "A".into(), market: "KOSPI".into(), start: 0, bars }] }
}
fn go(p: &Panel, r: Rules, c: Costs) -> Outcome {
    run(p, &Universe { size: 1, ..Default::default() }, &Signal::parse("ret1:high").unwrap(), &r, &c, 69, p.dates.len() - 1)
}

#[test]
fn stop_is_live_on_the_entry_day() {
    let o = go(&one(&[[10000., 10100., 9500., 9900.], [9900.; 4]]), Rules::default(), FREE);
    assert_eq!((o.trades[0].t_in, o.trades[0].t_out, o.trades[0].why), (70, 70, Why::Stop));
    assert!((o.trades[0].net + 0.04).abs() < 1e-9);
}
#[test]
fn gap_through_stop_fills_at_the_open() {
    let o = go(&one(&[[10000.; 4], [9000., 9100., 8900., 9000.], [9000.; 4]]), Rules::default(), FREE);
    assert!((o.trades[0].net + 0.10).abs() < 1e-9, "{}", o.trades[0].net);
}
#[test]
fn stop_wins_when_both_levels_trade() {
    let o = go(&one(&[[10000., 11000., 9500., 10500.], [10500.; 4]]), Rules::default(), FREE);
    assert_eq!(o.trades[0].why, Why::Stop);
}
#[test]
fn round_trip_costs_are_charged_once() {
    let r = Rules { stop: 0.0, take: 0.0, lock: 0.0, hold: 1, ..Default::default() };
    let o = go(&one(&[[10000.; 4], [10000.; 4]]), r, Costs::Y2026);
    // 0.23% fees and tax plus one 10-won tick on each side.
    assert!((o.trades[0].net + 0.0043).abs() < 1e-4, "{}", o.trades[0].net);
}
#[test]
fn delisting_takes_the_haircut_and_limit_up_cannot_be_bought() {
    let mut p = one(&[[10000.; 4], [10000.; 4]]);
    p.dates.extend([20300101, 20300102]);
    let o = go(&p, Rules::default(), FREE);
    assert!(o.trades.iter().any(|t| t.why == Why::Delisted && (t.net + 0.5).abs() < 1e-6));
    assert!(!one(&[[13000.; 4]]).buyable(0, 70));
}
/// Changing the future must not change any decision or factor made in the past.
#[test]
fn no_lookahead() {
    let a = synth::market(3, 60, 400, 0.05);
    let mut b = synth::market(3, 60, 400, 0.05);
    for s in &mut b.series { for x in s.bars.iter_mut().skip(251) { x.o *= 1.2; x.h *= 1.3; x.l *= 0.7; x.c *= 0.8; x.val *= 9.0; x.fgn = 1e6; } }
    for t in [100, 200, 250] {
        assert_eq!(a.universe(t, &uni()), b.universe(t, &uni()));
        for s in ["bot", "ret5:low", "fgn20:high", "illiq20:low"] {
            let s = Signal::parse(s).unwrap();
            assert_eq!(s.pick(&a, &a.universe(t, &uni()), t), s.pick(&b, &b.universe(t, &uni()), t));
        }
    }
    let r = |p: &Panel| run(p, &uni(), &Signal::Bot, &Rules::default(), &Costs::Y2026, 60, 250).daily;
    assert_eq!(r(&a), r(&b));
    let s = |p: &Panel| factors::scan(p, &uni(), &Costs::Y2026, 60, 250).iter().map(|x| x.net_t).collect::<Vec<_>>();
    assert_eq!(s(&a), s(&b));
}
#[test]
fn scan_ignores_noise_and_finds_a_planted_edge() {
    let mut false_alarms = 0;
    for seed in 1..=10 {
        let r = factors::scan(&synth::market(seed, 125, 700, 0.0), &uni(), &Costs::Y2026, 60, 698);
        false_alarms += r.iter().any(|x| x.net_t >= factors::hurdle(r.len())) as usize;
    }
    assert!(false_alarms <= 1, "{false_alarms} of 10 noise markets raised an alarm");
    let r = factors::scan(&synth::market(11, 125, 1000, 0.10), &uni(), &Costs::Y2026, 60, 998);
    assert_eq!((r[0].name.as_str(), r[0].high), ("ret5", false));
    assert!(r[0].net_t >= factors::hurdle(r.len()));
}
#[test]
fn gate_rejects_noise_and_accepts_a_strong_edge() {
    let rules = Rules { stop: 0.0, take: 0.0, lock: 0.0, hold: 5, max_pos: 12, pos_pct: 0.08, ..Default::default() };
    let test = |p: &Panel, s: &str| {
        let s = Signal::parse(s).unwrap();
        let o = run(p, &uni(), &s, &rules, &Costs::Y2026, 60, 998);
        let d = run(p, &uni(), &s, &rules, &Costs::Y2026.doubled(), 60, 998);
        gate(&o, &d, &benchmark(p, &uni(), 60, 998), 84, 0.0)
    };
    for seed in 1..=5 { assert!(!test(&synth::market(seed, 125, 1000, 0.0), "ret5:low").pass()); }
    let v = test(&synth::market(11, 125, 1000, 0.15), "ret5:low");
    assert!(v.pass(), "{:?}", v.checks);
}
/// On pure noise no stop level can beat another by more than luck and turnover costs.
#[test]
fn tight_stops_do_not_create_profit_from_noise() {
    let avg = |stop: f64| (1..=20).map(|s| {
        let p = synth::market(s, 125, 700, 0.0);
        run(&p, &uni(), &Signal::Bot, &Rules { stop, ..Default::default() }, &Costs::Y2026, 60, 698).mean_trade()
    }).sum::<f64>() / 20.0;
    let (tight, wide) = (avg(0.02), avg(0.05));
    println!("average net trade on noise: 2% stop {:.3}%, 5% stop {:.3}%", tight * 100.0, wide * 100.0);
    assert!(tight < 0.0 && wide < 0.0 && tight - wide < 0.001);
}
