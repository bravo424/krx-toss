use sra_krx::{date, digest, engine, factors, krx, ledger::Ledger, legacy, market::Costs, notify::Notify, panel::{Panel, Universe}, paper, pnl, report, risk, stats, synth, toss, Res};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

const HELP: &str = "sra - KRX research core (contains no order-sending code)

  fetch-krx  --key-file F --from YYYYMMDD [--to D] [--max-calls 9500]   all listed stocks, day by day
  fetch-flow --creds F --from YYYYMMDD [--refresh]                      Toss foreign/institution net buying
  check                                                                 coverage and quality of the data
  scan                                                                  test every factor on the research period
  backtest   --signal S [rules]                                         run one strategy through the gate
  holdout    --signal S [rules]                                         one-time test on unseen data
  fetch-trades --creds F --from YYYYMMDD                                past orders, fees and holdings from Toss
  pnl        --db F [--out report.html]                                 profit report from your trade records
  paper      --signal S --creds F [--capital N] [--rehearsal]           one day of paper trading (08:30-15:30 KST)
  paper-cash --amount N                                                add (or with -N remove) paper money
  mail       --db F --creds F [--notify F] [--period daily]            e-mail the reports due after today's close
  notify-test [--notify F]                                             send a test alert and a test e-mail
  demo                                                                  prove the lab on fake markets
  parity     --dir D                                                    old Python engine, exact port

  signals:  bot | bot-dip | bot-momentum | <factor>:high | <factor>:low
  rules:    --stop 0.04 --take 0.08 --lock 0.06 --hold 5 --max-pos 7 --pos-pct 0.10    (0 disables stop/take/lock)
  common:   --data DIR (default: data)  --universe 200";

struct Args { cmd: String, f: HashMap<String, String> }
impl Args {
    fn parse() -> Res<Args> {
        let mut it = std::env::args().skip(1);
        let cmd = it.next().unwrap_or_else(|| "help".into());
        let known = ["key-file", "from", "to", "max-calls", "creds", "refresh", "signal", "stop", "take", "lock", "hold", "max-pos", "pos-pct", "data", "universe", "dir", "base", "db", "out", "capital", "rehearsal", "amount", "notify", "period"];
        let mut f = HashMap::new();
        while let Some(a) = it.next() {
            let k = a.strip_prefix("--").ok_or(format!("unexpected argument '{a}'"))?.to_string();
            if !known.contains(&k.as_str()) { return Err(format!("unknown option --{k}")); }
            let v = if k == "refresh" || k == "rehearsal" { "1".into() } else { it.next().ok_or(format!("--{k} needs a value"))? };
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

fn strategy_id(name: &str, r: &engine::Rules, uni: &Universe) -> String {
    format!("bt:{name}|stop{} take{} lock{} hold{} n{} w{} u{}", r.stop, r.take, r.lock, r.hold, r.max_pos, r.pos_pct, uni.size)
}

fn strategy(a: &Args, holdout: bool) -> Res<()> {
    let name = a.req("signal")?;
    let (sig, r, uni) = (factors::Signal::parse(name)?, a.rules()?, a.universe()?);
    let (p, dir, c) = (load(a)?, a.data(), Costs::Y2026);
    let cut = split(&p, &dir)?;
    let id = strategy_id(name, &r, &uni);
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
        if ok {
            let x: Vec<f64> = o.trades.iter().map(|t| t.net).collect();
            led.add("approved", &[(id.clone(), 0.0)])?;
            led.add("expect-mean", &[(id.clone(), stats::mean(&x))])?;
            led.add("expect-sd", &[(id, stats::sd(&x))])?;
        }
        println!("  => {}", if ok { "HOLDS UP: approved for paper trading" } else { "FAILED out of sample: discard it" });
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

/// Names and latest closes from the newest KRX file, when there is one.
fn latest_krx(dir: &Path) -> Option<(u32, BTreeMap<String, report::Mark>)> {
    let (d, p) = std::fs::read_dir(dir).ok()?.filter_map(|e| { let p = e.ok()?.path(); Some((date::parse(p.file_stem()?.to_str()?)?, p)) })
        .filter(|x| x.1.metadata().is_ok_and(|m| m.len() > 0)).max()?;
    let text = std::fs::read_to_string(p).ok()?;
    Some((d, text.lines().filter_map(|l| {
        let c: Vec<&str> = l.split(',').collect();
        Some((c.first()?.to_string(), report::Mark { name: c.get(2)?.to_string(), last: c.get(6)?.parse().ok() }))
    }).collect()))
}

struct RealAccount { book: pnl::Book, exact: bool, checks: Vec<report::Check>, marks: BTreeMap<String, report::Mark>, note: String, mismatch: Option<String> }

fn real_account(a: &Args) -> Res<RealAccount> {
    let mut mismatch = None;
    let dir = a.data().join("pnl");
    let bot = pnl::read_blotter(Path::new(a.req("db")?))?;
    let broker = pnl::read_broker(&dir)?;
    let mut checks = vec![];
    let mut add = |ok: bool, text: String| checks.push(report::Check { ok, text });

    let found = pnl::find_merges(&bot.fills);
    let merges: Vec<pnl::Merge> = found.iter().map(|m| m.1.clone()).collect();
    let bot_fills: Vec<pnl::Fill> = bot.fills.iter().enumerate().filter(|(i, _)| !found.iter().any(|m| m.0 == *i)).map(|x| x.1.clone()).collect();
    let (book, exact, holdings) = match broker {
        Some(mut b) => {
            let (buys, sells) = pnl::missing(&bot.filled, &b.ids);
            let list = |v: &[&pnl::BotOrder]| v.iter().take(12).map(|o| format!("{} ({} on {})", o.code, o.qty, date::iso(pnl::kst(o.ts).0))).collect::<Vec<_>>().join(", ");
            if buys.is_empty() {
                if !sells.is_empty() { add(false, format!("The bot recorded {} sale{} that Toss does not have, so the shares were not sold that way: {}{}.", sells.len(), if sells.len() == 1 { "" } else { "s" }, list(&sells), if sells.len() > 12 { ", and more" } else { "" })); }
                pnl::borrow_levels(&mut b.fills, &bot_fills);
                (pnl::build(&b.fills, &merges, &Costs::Y2026), true, Some(b.holdings))
            } else {
                // Part of a history gives a confident wrong total, so fall back to the estimate.
                let first = bot.filled.iter().map(|o| o.ts).min().unwrap_or(0);
                add(false, format!("The Toss order history is incomplete: {} of the bot's {} purchases are missing. This report uses the bot's records instead. Run fetch-trades again with --from {} or earlier.",
                    buys.len(), bot.filled.iter().filter(|o| o.buy).count(), pnl::kst(first).0));
                (pnl::build(&bot_fills, &merges, &Costs::Y2026), false, Some(b.holdings))
            }
        }
        None => (pnl::build(&bot_fills, &merges, &Costs::Y2026), false, None),
    };
    let net: f64 = book.trades.iter().map(|t| t.net()).sum();
    if (net - bot.recorded).abs() >= 1000.0 { add(false, format!("The bot recorded {} in total; the corrected figure is {}.", report::won(bot.recorded), report::won(net))); }
    if !bot.practice.is_empty() { add(false, format!("Removed {} practice trade{} the bot had counted as real: {}.", bot.practice.len(), if bot.practice.len() == 1 { "" } else { "s" }, bot.practice.iter().map(|p| p.0.clone()).collect::<Vec<_>>().join(", "))); }
    for m in &merges { add(false, format!("{}: {} shares became {} around {}. The bot booked that share merger as a sale; it is treated as a merger here.", m.code, m.from, m.to, date::iso(pnl::kst(m.ts).0))); }
    for (c, q) in &book.unmatched { add(false, format!("{c}: {q} shares were sold with no purchase on record, so they are left out. Fetch trades from an earlier date.")); }

    // Shares implied by the trade history must equal what is actually held.
    let mut held: BTreeMap<String, i64> = BTreeMap::new();
    for l in &book.open { *held.entry(l.code.clone()).or_default() += l.qty; }
    let compare = |real: &BTreeMap<String, i64>| -> Vec<String> {
        held.keys().chain(real.keys()).collect::<BTreeSet<_>>().into_iter().filter_map(|c| {
            let (h, r) = (held.get(c).copied().unwrap_or(0), real.get(c).copied().unwrap_or(0));
            (h != r).then(|| format!("{c} ({h} by history, {r} held)"))
        }).collect()
    };
    match &holdings {
        Some(h) => {
            let real: BTreeMap<String, i64> = h.iter().map(|(k, v)| (k.clone(), v.qty)).collect();
            let d = compare(&real);
            if d.is_empty() { add(true, format!("Trade history matches your Toss holdings ({} stocks).", real.len())); } else { mismatch = Some(d.join(", ")); add(false, format!("Trade history and Toss holdings differ: {}.", d.join(", "))); }
            let d: Vec<String> = bot.positions.iter().filter(|(c, q)| real.get(*c) != Some(q)).map(|(c, q)| format!("{c} (bot {q}, Toss {})", real.get(c).unwrap_or(&0))).collect();
            if !d.is_empty() { add(false, format!("The bot's position list is out of date: {}.", d.join(", "))); }
            let d: Vec<String> = h.iter().filter(|(c, _)| !bot.positions.contains_key(*c)).map(|(c, x)| format!("{} {c} ({} shares)", x.name, x.qty)).collect();
            if !d.is_empty() { add(false, format!("You hold these, but the bot does not know it, so it has set no stop for them: {}.", d.join(", "))); }
        }
        None => {
            let d = compare(&bot.positions);
            if d.is_empty() { add(true, format!("Trade history matches the bot's {} open positions.", bot.positions.len())); } else { add(false, format!("Trade history and the bot's positions differ: {}.", d.join(", "))); }
            add(false, "Not compared with Toss yet. Run fetch-trades for real prices, fees and holdings.".into());
        }
    }

    let krx = latest_krx(&a.data().join("krx"));
    let mut note = if holdings.is_some() { "Last prices from Toss when trades were fetched".into() } else if let Some((d, _)) = &krx { format!("Last prices are the KRX close on {}", date::iso(*d)) } else { "No current prices yet, so open profit is not shown".to_string() };
    if merges.iter().any(|m| book.open.iter().any(|l| l.code == m.code)) { note += ". Merged holdings are shown on the new share count"; }
    let mut marks = krx.map(|k| k.1).unwrap_or_default();
    for (c, h) in holdings.iter().flatten() { marks.insert(c.clone(), report::Mark { name: h.name.clone(), last: Some(h.last) }); }

    Ok(RealAccount { book, exact, checks, marks, note, mismatch })
}

fn pnl_report(a: &Args) -> Res<()> {
    let RealAccount { book, exact, checks, marks, note, .. } = real_account(a)?;
    let dir = a.data().join("pnl");
    let input = report::Input { book: &book, marks: &marks, checks: &checks, exact, mark_note: note };
    let s = report::summary(&input);
    let out = a.f.get("out").map_or(dir.join("report.html"), PathBuf::from);
    if let Some(d) = out.parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())?; }
    std::fs::write(&out, report::html(&input)).map_err(|e| format!("{}: {e}", out.display()))?;
    println!("{} net from {} closed trades ({:.0}% made money), {:+.2}% on average{}", report::won(s.net), s.trades, s.wins as f64 / s.trades.max(1) as f64 * 100.0, s.mean_pct * 100.0, if exact { "" } else { "  [estimate]" });
    println!("{} before costs, {} in fees and tax. {} positions open.", report::won(s.gross), report::group(s.cost), book.open.len());
    for c in input.checks { println!("  [{}] {}", if c.ok { "ok" } else { "review" }, c.text); }
    println!("Report: {}", out.display());
    Ok(())
}

fn fetch_trades(a: &Args) -> Res<()> {
    let from = a.day("from")?.ok_or("--from is required")?;
    let mut t = toss::Toss::new(Path::new(a.req("creds")?), a.f.get("base").map_or(toss::BASE, String::as_str))?;
    let (o, h) = t.fetch_trades(&a.data().join("pnl"), from)?;
    println!("Saved {o} filled orders since {} and {h} holdings.", date::iso(from));
    Ok(())
}

fn now() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) }

/// Runs one session: prepares at 08:30, trades from the open, watches prices, stops at the close.
/// Safe to restart at any time; the account is saved after every change.
fn paper_day(a: &Args) -> Res<()> {
    let name = a.req("signal")?;
    let (sig, r, uni) = (factors::Signal::parse(name)?, a.rules()?, a.universe()?);
    let id = strategy_id(name, &r, &uni);
    let rehearsal = a.f.contains_key("rehearsal");
    if !rehearsal && !Ledger::open(&a.data())?.approved(&id) {
        return Err("this strategy has not passed `holdout`. To try out the machinery anyway, add --rehearsal; its results are not evidence.".into());
    }
    let dir = a.data().join(if rehearsal { "rehearsal" } else { "paper" });
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let (file, trades) = (dir.join("account.txt"), dir.join("trades.csv"));
    let say = |s: &str| { let (d, t) = pnl::kst(now()); println!("{} {t} {s}", date::iso(d)); };
    let phone = notifier(a)?;
    let tag = if rehearsal { "[연습]" } else { "[모의]" };
    let tell = |s: &str| { say(s); phone.alert(&format!("{tag} {s}")); };

    let mut toss = toss::Toss::new(Path::new(a.req("creds")?), a.f.get("base").map_or(toss::BASE, String::as_str))?;
    let day = date::today_kst();
    let Some(s) = toss.session(day)? else { say("Korea is closed today."); return Ok(()) };
    if now() >= s.close { say("Today's session is already over."); return Ok(()); }
    let start = s.open - 30 * 60;
    if now() < start { say(&format!("Waiting until {} KST.", pnl::kst(start).1)); }
    while now() < start { std::thread::sleep(std::time::Duration::from_secs(5)); }

    let mut acct = match paper::Account::load(&file)? {
        Some(x) if x.id != id => return Err(format!("{} belongs to another strategy ({}). Move that folder away to start a new one.", dir.display(), x.id)),
        Some(x) => x,
        None => {
            let c: f64 = a.req("capital").map_err(|_| "a new paper account needs --capital")?.parse().ok().filter(|c: &f64| *c > 0.0 && c.is_finite()).ok_or("--capital must be a positive number")?;
            std::fs::write(dir.join("capital.txt"), c.to_string()).map_err(|e| e.to_string())?;
            paper::Account::new(&id, c)
        }
    };
    let p = load(a)?;
    let last = p.dates.len() - 1;
    let fresh = p.dates[last] == s.previous;
    if !fresh { tell(&format!("Price history ends {}, but the last session was {}. No buying today; existing positions are still managed.", date::iso(p.dates[last]), date::iso(s.previous))); }
    acct.start_day(day, &p);
    let closes: BTreeMap<String, f64> = p.series.iter().filter_map(|x| Some((x.code.clone(), x.at(last)?.c as f64))).collect();
    let picks: Vec<(String, f64)> = if fresh { sig.pick(&p, &p.universe(last, &uni), last).into_iter().take(40).map(|k| (p.series[k].code.clone(), closes[&p.series[k].code])).collect() } else { vec![] };
    acct.save(&file)?;
    tell(&format!("Ready: {} held, {} candidates, account {}.", acct.pos.len(), picks.len(), report::won(acct.equity()).trim_start_matches('+')));

    let (limits, costs) = (risk::Limits::default(), Costs::Y2026);
    let desk = paper::Desk { rules: &r, limits: &limits, costs: &costs, at_level: false };
    let (mut mode, mut failures, mut warned) = (None, 0u32, BTreeSet::new());
    // The first minute settles the opening auction, so no price from yesterday can slip in.
    while now() < s.open + 60 { std::thread::sleep(std::time::Duration::from_secs(1)); }
    while now() < s.close {
        let mut want: Vec<String> = acct.pos.iter().map(|q| q.code.clone()).collect();
        if !acct.opened { want.extend(picks.iter().map(|x| x.0.clone())); want.sort(); want.dedup(); }
        if !want.is_empty() {
            match toss.prices(&want) {
                Err(e) => {
                    failures += 1;
                    if failures == 1 { say(&format!("No prices: {e}")); }
                    if failures == 4 || failures % 40 == 0 { tell(&format!("No prices ({failures} in a row): {e}. Stops are not being watched.")); }
                }
                Ok(v) => {
                    if failures >= 4 { tell("Prices are back."); }
                    failures = 0;
                    let got = v.into_iter().filter(|x| x.2.map_or(true, |t| t >= s.open)).map(|x| (x.0, x.1)).collect();
                    let (px, odd) = paper::plausible(got, &closes);
                    for c in odd { if warned.insert(c.clone()) { tell(&format!("{c}: price is more than 30% from yesterday's close. Possible split; leaving it alone.")); } }
                    let before = acct.pos.len();
                    let was_open = acct.opened;
                    let (mut done, _) = acct.open(&px, &picks, &p, &desk);
                    if !was_open { tell(&format!("Opening trades: sold {}, bought {}.", done.len(), acct.pos.len() + done.len() - before)); }
                    let (more, m) = acct.tick(&px, &desk);
                    done.extend(more);
                    for c in &done { paper::append(&trades, &paper::describe(c))?; tell(&format!("Sold {} ({}): {}", c.code, c.why, report::won(c.net))); }
                    if mode != Some(m) {
                        match m {
                            risk::Mode::Normal => {}
                            risk::Mode::Half => tell("Account is 5% below its high: new positions are halved."),
                            risk::Mode::NoBuys => tell("Daily loss limit: no buying today or next session."),
                            risk::Mode::Halted => tell("Account is 10% below its high: everything sold, trading is off until you decide otherwise."),
                        }
                        mode = Some(m);
                    }
                    acct.save(&file)?;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(15).min(std::time::Duration::from_secs((s.close - now()).max(0) as u64)));
    }
    let e = acct.equity();
    paper::append(&dir.join("equity.csv"), &format!("{},{e:.0},{},{:.4}", date::iso(day), acct.pos.len(), acct.guard.drawdown(e)))?;
    tell(&format!("Closed. Paper account ₩{}, {} today, {} held.", report::group(e), report::won(e - acct.guard.day_start), acct.pos.len()));
    Ok(())
}

fn notifier(a: &Args) -> Res<Notify> { Notify::open(Path::new(a.f.get("notify").map_or("config/notify.txt", String::as_str))) }

fn notify_test(a: &Args) -> Res<()> {
    let n = notifier(a)?;
    if !n.has_telegram() && !n.has_mail() { return Err("nothing is set up yet. Copy notify.example.txt to config/notify.txt and fill it in.".into()); }
    let mut bad = false;
    let mut show = |what: &str, on: bool, r: &dyn Fn() -> Res<()>| match if on { r() } else { println!("{what}: not set up"); return } {
        Ok(()) => println!("{what}: sent"),
        Err(e) => { bad = true; println!("{what}: FAILED, {e}") }
    };
    show("Telegram", n.has_telegram(), &|| n.telegram("SRA 알림 테스트입니다."));
    show("E-mail", n.has_mail(), &|| n.mail("[SRA] 이메일 테스트", "<p>SRA 이메일 테스트입니다. 이 메일이 보이면 설정이 끝난 것입니다.</p>", &a.data().join("mail").join("out.eml")));
    if bad { Err("see above".into()) } else { Ok(()) }
}

fn paper_state(dir: &Path, led: &Ledger) -> Res<Option<digest::Paper>> {
    let Some(x) = paper::Account::load(&dir.join("account.txt"))? else { return Ok(None) };
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    let mut p = digest::Paper { expect: led.value("expect-mean", &x.id).zip(led.value("expect-sd", &x.id)), halted: x.guard.halted, id: x.id, ..Default::default() };
    for l in read("equity.csv").lines() {
        let c: Vec<&str> = l.split(',').collect();
        if let (4, Some(d)) = (c.len(), date::parse(c[0])) { p.equity.push((d, c[1].parse().unwrap_or(0.0), c[3].parse().unwrap_or(0.0))); }
    }
    for l in read("trades.csv").lines() {
        let c: Vec<&str> = l.split(',').collect();
        let n = |i: usize| c.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        if let (8, Some(d)) = (c.len(), date::parse(c[0])) { p.trades.push((d, c[1].into(), n(6), n(6) / (n(3) * n(4)).max(1.0), c[7].into())); }
    }
    p.capital = read("capital.txt").trim().parse().unwrap_or(p.equity.first().map_or(1.0, |e| e.1));
    Ok(Some(p))
}

/// E-mails whatever is due after today's session. Each report goes out once, so it is safe to repeat.
fn mail(a: &Args) -> Res<()> {
    let n = notifier(a)?;
    let mut toss = toss::Toss::new(Path::new(a.req("creds")?), a.f.get("base").map_or(toss::BASE, String::as_str))?;
    let day = date::today_kst();
    let forced = match a.f.get("period").map(String::as_str) { None => None, Some("daily") => Some(digest::Kind::Daily), Some("weekly") => Some(digest::Kind::Weekly), Some("monthly") => Some(digest::Kind::Monthly), Some(x) => return Err(format!("unknown period '{x}'")) };
    let kinds = match (forced, toss.session(day).map_err(|e| { n.alert(&format!("[보고서] 토스에 접속하지 못해 오늘 보고서를 보내지 못했습니다: {e}")); e })?) {
        (Some(k), _) => vec![k],
        (None, None) => { println!("Korea is closed today; no report."); return Ok(()) }
        (None, Some(s)) if now() < s.close => return Err("today's session is not over yet".into()),
        (None, Some(s)) => digest::due(day, s.next),
    };
    // Report on fresh data where possible, but a report with a warning beats no report.
    if let Err(e) = toss.fetch_trades(&a.data().join("pnl"), a.day("from")?.unwrap_or(20260801)) { println!("Could not refresh trades: {e}"); }
    let real = real_account(a);
    if let Err(e) = &real { println!("Real account: {e}"); }
    let real = real.ok();
    let led = Ledger::open(&a.data())?;
    let paper = paper_state(&a.data().join("paper"), &led)?;
    let sent = a.data().join("mail").join("sent.txt");
    let done = std::fs::read_to_string(&sent).unwrap_or_default();
    for k in kinds {
        let key = format!("{day} {k:?}");
        if forced.is_none() && done.lines().any(|l| l == key) { println!("{} report already sent.", k.label()); continue; }
        let since = k.start(day);
        let of = |kind: &str| led.log.iter().filter(|x| x.0 >= since && x.1 == kind).map(|x| x.2.clone()).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>();
        let res = digest::Research { total: led.count(), tried: of("trial").len(), passed: of("pass"), holdouts: of("holdout"), approved: of("approved") };
        let view = real.as_ref().map(|r| digest::Real { book: &r.book, exact: r.exact, marks: &r.marks, mismatch: r.mismatch.clone() });
        let (title, html) = digest::build(k, day, view.as_ref(), paper.as_ref(), &res);
        std::fs::create_dir_all(a.data().join("mail")).map_err(|e| e.to_string())?;
        std::fs::write(a.data().join("mail").join(format!("{day}-{k:?}.html")), format!("<meta charset='utf-8'>{html}")).map_err(|e| e.to_string())?;
        if let Err(e) = n.mail(&title, &html, &a.data().join("mail").join("out.eml")) {
            n.alert(&format!("[보고서] {} 이메일을 보내지 못했습니다: {e}", k.label()));
            return Err(e);
        }
        if forced.is_none() { paper::append(&sent, &key)?; }
        println!("Sent: {title}");
    }
    Ok(())
}

fn paper_cash(a: &Args) -> Res<()> {
    let file = a.data().join("paper").join("account.txt");
    let mut x = paper::Account::load(&file)?.ok_or("there is no paper account yet")?;
    let n: f64 = a.req("amount")?.parse().map_err(|_| "--amount must be a number")?;
    if !n.is_finite() || x.cash + n < 0.0 { return Err("not enough paper cash".into()); }
    x.guard.cash_moved(x.equity(), n);
    x.cash += n;
    x.save(&file)?;
    println!("Paper account is now ₩{}.", report::group(x.equity()));
    Ok(())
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
        "fetch-trades" => fetch_trades(&a),
        "pnl" => pnl_report(&a),
        "paper" => paper_day(&a),
        "paper-cash" => paper_cash(&a),
        "mail" => mail(&a),
        "notify-test" => notify_test(&a),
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
