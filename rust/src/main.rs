use sra_krx::{date, engine, factors, krx, ledger::Ledger, legacy, market::Costs, panel::{Panel, Universe}, stats, synth, toss, Res};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

const HELP: &str = "sra - KRX research core (contains no order-sending code)

  fetch-krx  --key-file F --from YYYYMMDD [--to D] [--max-calls 9500]   all listed stocks, day by day
  fetch-flow --creds F --from YYYYMMDD [--refresh]                      Toss foreign/institution net buying
  check                                                                 coverage and quality of the data
  scan                                                                  test every factor on the research period
  backtest   --signal S [rules]                                         run one strategy through the gate
  holdout    --signal S [rules]                                         one-time test on unseen data
  demo                                                                  prove the lab on fake markets
  parity     --dir D                                                    old Python engine, exact port

  signals:  bot | bot-dip | bot-momentum | <factor>:high | <factor>:low
  rules:    --stop 0.04 --take 0.08 --lock 0.06 --hold 5 --max-pos 12 --pos-pct 0.08   (0 disables stop/take/lock)
  common:   --data DIR (default: data)  --universe 200";

struct Args { cmd: String, f: HashMap<String, String> }
impl Args {
    fn parse() -> Res<Args> {
        let mut it = std::env::args().skip(1);
        let cmd = it.next().unwrap_or_else(|| "help".into());
        let known = ["key-file", "from", "to", "max-calls", "creds", "refresh", "signal", "stop", "take", "lock", "hold", "max-pos", "pos-pct", "data", "universe", "dir", "base"];
        let mut f = HashMap::new();
        while let Some(a) = it.next() {
            let k = a.strip_prefix("--").ok_or(format!("unexpected argument '{a}'"))?.to_string();
            if !known.contains(&k.as_str()) { return Err(format!("unknown option --{k}")); }
            let v = if k == "refresh" { "1".into() } else { it.next().ok_or(format!("--{k} needs a value"))? };
            f.insert(k, v);
        }
        Ok(Args { cmd, f })
    }
    fn req(&self, k: &str) -> Res<&str> { self.f.get(k).map(String::as_str).ok_or(format!("--{k} is required")) }
    fn num<T: std::str::FromStr>(&self, k: &str, d: T) -> Res<T> {
        self.f.get(k).map_or(Ok(d), |v| v.parse().map_err(|_| format!("--{k}: bad value '{v}'")))
    }
    fn day(&self, k: &str) -> Res<Option<u32>> {
        self.f.get(k).map(|v| date::parse(v).ok_or(format!("--{k}: bad date '{v}'"))).transpose()
    }
    fn data(&self) -> PathBuf { PathBuf::from(self.f.get("data").map_or("data", String::as_str)) }
    fn universe(&self) -> Res<Universe> { Ok(Universe { size: self.num("universe", 200)?, ..Default::default() }) }
    fn rules(&self) -> Res<engine::Rules> {
        let d = engine::Rules::default();
        let r = engine::Rules { stop: self.num("stop", d.stop)?, take: self.num("take", d.take)?, lock: self.num("lock", d.lock)?, hold: self.num("hold", d.hold)?,
            max_pos: self.num("max-pos", d.max_pos)?, pos_pct: self.num("pos-pct", d.pos_pct)?, ..d };
        let frac = |x: f64| (0.0..1.0).contains(&x);
        if !frac(r.stop) || !frac(r.take) || !frac(r.lock) || r.hold == 0 || r.max_pos == 0 || !(r.pos_pct > 0.0 && r.pos_pct <= 1.0) {
            return Err("rules out of range".into());
        }
        Ok(r)
    }
}

fn load(a: &Args) -> Res<Panel> {
    let p = krx::load(&a.data().join("krx"), Some(&a.data().join("flow")))?;
    if p.dates.len() < 300 { return Err(format!("only {} sessions of data; at least 300 are needed, and several years are better", p.dates.len())); }
    Ok(p)
}

/// The last 30% of history is locked away. The boundary is fixed on first use so that new data
/// cannot quietly move holdout sessions into the research period.
fn split(p: &Panel, dir: &Path) -> Res<usize> {
    let f = dir.join("holdout_from.txt");
    let d = match std::fs::read_to_string(&f) {
        Ok(s) => date::parse(&s).ok_or("holdout_from.txt is damaged")?,
        Err(_) => {
            let d = p.dates[p.dates.len() * 7 / 10];
            std::fs::write(&f, d.to_string()).map_err(|e| e.to_string())?;
            println!("Holdout locked from {} onward.", date::iso(d));
            d
        }
    };
    let i = p.dates.partition_point(|x| *x < d);
    if i < 200 || i + 60 > p.dates.len() { return Err(format!("holdout date {d} leaves too little data on one side")); }
    Ok(i)
}

fn report(o: &engine::Outcome, bench: &[f64]) {
    println!("  total {:+.1}%   Sharpe {:.2}   max drawdown {:.1}%   universe {:+.1}%", o.total() * 100.0, stats::sharpe_ann(&o.daily),
        stats::max_drawdown(&o.equity) * 100.0, (bench.iter().fold(1.0, |a, r| a * (1.0 + r)) - 1.0) * 100.0);
    println!("  {} trades   win rate {:.0}%   average {:+.2}% net per trade", o.trades.len(), o.win_rate() * 100.0, o.mean_trade() * 100.0);
    for w in [engine::Why::Stop, engine::Why::Take, engine::Why::Time, engine::Why::Delisted] {
        let x: Vec<f64> = o.trades.iter().filter(|t| t.why == w).map(|t| t.net).collect();
        if !x.is_empty() { println!("    {:<9}{:>6} trades  {:+.2}% average", format!("{w:?}"), x.len(), stats::mean(&x) * 100.0); }
    }
}

fn verdict(v: &engine::Verdict) {
    for (s, ok) in &v.checks { println!("  [{}] {s}", if *ok { "pass" } else { "FAIL" }); }
    println!("  => {}", if v.pass() { "PASSED" } else { "REJECTED" });
}

fn strategy(a: &Args, holdout: bool) -> Res<()> {
    let name = a.req("signal")?;
    let (sig, r, uni) = (factors::Signal::parse(name)?, a.rules()?, a.universe()?);
    let (p, dir, c) = (load(a)?, a.data(), Costs::Y2026);
    let cut = split(&p, &dir)?;
    let id = format!("bt:{name}|stop{} take{} lock{} hold{} n{} w{} u{}", r.stop, r.take, r.lock, r.hold, r.max_pos, r.pos_pct, uni.size);
    let mut led = Ledger::open(&dir)?;
    let (from, to) = if holdout {
        if !led.passed(&id) { return Err("this exact strategy has not passed `backtest`; the holdout stays locked".into()); }
        if led.holdout_spent(&id) { return Err("the holdout was already used for this strategy; a second look would not be a fair test".into()); }
        led.add("holdout", &[(id.clone(), 0.0)])?;
        (cut, p.dates.len() - 1)
    } else { (60, cut - 1) };
    let o = engine::run(&p, &uni, &sig, &r, &c, from, to);
    let bench = engine::benchmark(&p, &uni, from, to);
    let s = stats::sd(&o.daily);
    if !holdout { led.add("trial", &[(id.clone(), if s > 0.0 { stats::mean(&o.daily) / s } else { 0.0 })])?; }
    println!("{name}  {} to {}  ({})", date::iso(p.dates[from]), date::iso(p.dates[to]), if holdout { "HOLDOUT" } else { "research period" });
    report(&o, &bench);
    if holdout {
        let ok = o.total() > 0.0 && stats::nw_t(&o.daily, 5) > 1.65;
        println!("  => {}", if ok { "HOLDS UP: candidate for paper trading" } else { "FAILED out of sample: discard it" });
        return Ok(());
    }
    let d = engine::run(&p, &uni, &sig, &r, &c.doubled(), from, to);
    let v = engine::gate(&o, &d, &bench, led.count(), led.variance());
    verdict(&v);
    if v.pass() { led.add("pass", &[(id, 0.0)])?; println!("  Next: run `holdout` with the same options. It works once."); }
    Ok(())
}

fn print_scan(res: &[factors::FactorResult], bar: f64, top: usize) {
    println!("  {:<18}{:>5}{:>9}{:>12}{:>8}{:>12}{:>8}", "buy", "hold", "rank IC", "gross edge", "t", "after costs", "t");
    for r in res.iter().take(top) {
        println!("  {:<18}{:>4}d{:>9.3}{:>11.2}%{:>8.2}{:>11.2}%{:>8.2}{}", format!("{}:{}", r.name, if r.high { "high" } else { "low" }), r.horizon, r.ic,
            r.excess * 100.0, r.t, r.net_excess * 100.0, r.net_t, if r.net_t >= bar { "  <== clears the bar" } else { "" });
    }
}

fn scan(a: &Args) -> Res<()> {
    let (p, dir, uni) = (load(a)?, a.data(), a.universe()?);
    let cut = split(&p, &dir)?;
    let res = factors::scan(&p, &uni, &Costs::Y2026, 60, cut - 1);
    let mut led = Ledger::open(&dir)?;
    led.add("trial", &res.iter().map(|r| (format!("scan:{}:{}:{}d|u{}", r.name, if r.high { "high" } else { "low" }, r.horizon, uni.size), r.sr)).collect::<Vec<_>>())?;
    let bar = factors::hurdle(led.count());
    println!("Edge over the equal-weight universe, {} to {}. {} ideas tested so far, so the bar is t >= {bar:.2}.", date::iso(p.dates[60]), date::iso(p.dates[cut - 1]), led.count());
    print_scan(&res, bar, 20);
    Ok(())
}

fn check(a: &Args) -> Res<()> {
    let p = krx::load(&a.data().join("krx"), Some(&a.data().join("flow")))?;
    let last = p.dates.len() - 1;
    let ended = p.series.iter().filter(|s| s.last_t() + 5 < last).count();
    let splits: usize = p.series.iter().map(|s| s.bars.windows(2).filter(|w| w[0].present() && w[1].present() && (w[0].af / w[1].af - 1.0).abs() > 0.02).count()).sum();
    let flow = p.series.iter().filter(|s| s.bars.iter().any(|b| b.fgn.is_finite())).count();
    // KRX moves are capped at 30%; larger ones after adjustment mean a data problem (first-day listings aside).
    let wild: Vec<String> = p.series.iter().flat_map(|s| s.bars.windows(2).enumerate().skip(1)
        .filter(|(_, w)| w[0].present() && w[1].present() && (w[1].ac() / w[0].ac() - 1.0).abs() > 0.31)
        .map(|(i, _)| format!("{} {}", s.code, p.dates[s.start + i + 1])).collect::<Vec<_>>()).collect();
    println!("{} sessions, {} to {}", p.dates.len(), date::iso(p.dates[0]), date::iso(p.dates[last]));
    println!("{} names, {ended} of them no longer listed (0 would mean survivorship bias)", p.series.len());
    println!("{splits} splits/mergers/rights issues adjusted, {flow} names with investor flow");
    println!("{} moves beyond the 30% daily limit after adjustment{}", wild.len(), if wild.is_empty() { String::new() } else { format!(": {}", wild[..wild.len().min(8)].join(", ")) });
    let gaps: Vec<String> = p.dates.windows(2).filter(|w| date::to_days(w[1]) - date::to_days(w[0]) > 10).map(|w| format!("{}..{}", w[0], w[1])).collect();
    println!("{} gaps longer than 10 days {}", gaps.len(), gaps.join(" "));
    Ok(())
}

fn fetch_flow(a: &Args) -> Res<()> {
    let from = a.day("from")?.ok_or("--from is required")?;
    let p = krx::load(&a.data().join("krx"), None)?;
    let uni = a.universe()?;
    let mut want: BTreeSet<String> = BTreeSet::new();
    for t in (0..p.dates.len()).filter(|&t| p.dates[t] >= from).step_by(5) {
        want.extend(p.universe(t, &uni).into_iter().map(|k| p.series[k].code.clone()));
    }
    println!("{} names were in the tradable universe at some point since {}", want.len(), date::iso(from));
    let mut t = toss::Toss::new(Path::new(a.req("creds")?), a.f.get("base").map_or(toss::BASE, String::as_str))?;
    toss::fetch_flow(&mut t, &a.data().join("flow"), &want.into_iter().collect::<Vec<_>>(), from, a.f.contains_key("refresh"))
}

fn demo() {
    let (uni, c) = (Universe { size: 120, ..Default::default() }, Costs::Y2026);
    for (label, edge) in [("Fake market with no edge (every result here is luck)", 0.0), ("Fake market with a planted edge: 5-day losers bounce", 0.10)] {
        let p = synth::market(11, 125, 1000, edge);
        let res = factors::scan(&p, &uni, &c, 60, 998);
        let bar = factors::hurdle(res.len());
        println!("\n{label}\n  {} ideas tested, bar t >= {bar:.2}, {} clear it", res.len(), res.iter().filter(|r| r.net_t >= bar).count());
        print_scan(&res, bar, 4);
    }
}

fn parity(a: &Args) -> Res<()> {
    let (h, k) = legacy::load(Path::new(a.req("dir")?))?;
    let (t, end) = legacy::run(&h, &k, 100_000_000, &legacy::LParams::default());
    for x in &t { println!("{},{},{},{},{},{},{},{}", x.sym, x.entry, x.exit, x.in_px, x.out_px, x.qty, x.pnl, x.why); }
    println!("END,{end}");
    Ok(())
}

fn go() -> Res<()> {
    let a = Args::parse()?;
    match a.cmd.as_str() {
        "fetch-krx" => {
            let key = std::fs::read_to_string(a.req("key-file")?).map_err(|e| format!("key file: {e}"))?;
            krx::fetch(&a.data().join("krx"), a.f.get("base").map_or(krx::BASE, String::as_str), key.trim(),
                a.day("from")?.ok_or("--from is required")?, a.day("to")?.unwrap_or(date::today_kst()), a.num("max-calls", 9500)?)
        }
        "fetch-flow" => fetch_flow(&a),
        "check" => check(&a),
        "scan" => scan(&a),
        "backtest" => strategy(&a, false),
        "holdout" => strategy(&a, true),
        "demo" => { demo(); Ok(()) }
        "parity" => parity(&a),
        "help" | "--help" | "-h" => { println!("{HELP}"); Ok(()) }
        c => Err(format!("unknown command '{c}'\n\n{HELP}")),
    }
}

fn main() {
    if let Err(e) = go() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
