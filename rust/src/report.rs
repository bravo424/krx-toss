//! Writes the PnL report: one self-contained HTML file that never leaves this computer.
use crate::date::{self, Ymd};
use crate::pnl::{kst, Book, Exit, Trade};
use crate::stats;
use std::collections::BTreeMap;

pub struct Mark { pub name: String, pub last: Option<f64> }
pub struct Check { pub ok: bool, pub text: String }
pub struct Input<'a> {
    pub book: &'a Book,
    pub marks: &'a BTreeMap<String, Mark>,
    pub checks: &'a [Check],
    /// Prices and fees come from the broker rather than the bot's own estimates.
    pub exact: bool,
    pub mark_note: String,
}

pub struct Summary { pub net: f64, pub gross: f64, pub cost: f64, pub trades: usize, pub wins: usize, pub mean_pct: f64, pub t: f64, pub open_cost: f64, pub open_pnl: Option<f64> }

pub fn summary(i: &Input) -> Summary {
    let t = &i.book.trades;
    let pct: Vec<f64> = t.iter().map(Trade::pct).collect();
    let open: Option<f64> = i.book.open.iter().map(|l| i.marks.get(&l.code).and_then(|m| m.last).map(|p| (p - l.px) * l.qty as f64)).sum();
    Summary {
        net: t.iter().map(Trade::net).sum(), gross: t.iter().map(|x| x.gross).sum(), cost: t.iter().map(|x| x.cost).sum(),
        trades: t.len(), wins: t.iter().filter(|x| x.net() > 0.0).count(), mean_pct: stats::mean(&pct), t: day_t(&i.book.trades),
        open_cost: i.book.open.iter().map(|l| l.px * l.qty as f64).sum(), open_pnl: if i.book.open.is_empty() { None } else { open },
    }
}

/// Strength of the average result, counting each selling day once. Trades closed on the same day
/// rise and fall together, so treating them as independent would overstate the evidence.
fn day_t(trades: &[Trade]) -> f64 {
    let mut d: BTreeMap<Ymd, Vec<f64>> = BTreeMap::new();
    for t in trades { d.entry(kst(t.t_out).0).or_default().push(t.pct()); }
    stats::nw_t(&d.values().map(|v| stats::mean(v)).collect::<Vec<_>>(), 5)
}

fn esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;") }

/// 1234567.8 -> 1,234,568
pub fn group(v: f64) -> String {
    let s = format!("{:.0}", v.abs());
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 { o.push(','); }
        o.push(c);
    }
    o
}
pub fn won(v: f64) -> String { format!("{}₩{}", if v.round() < 0.0 { "−" } else if v.round() > 0.0 { "+" } else { "" }, group(v)) }
fn pct(v: f64) -> String { format!("{}{:.2}%", if v < 0.0 { "−" } else { "+" }, v.abs() * 100.0) }

/// Round axis steps covering `lo..hi`.
fn ticks(lo: f64, hi: f64) -> Vec<f64> {
    let raw = ((hi - lo) / 4.0).max(1.0);
    let m = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0].into_iter().map(|k| k * m).find(|s| *s >= raw).unwrap_or(10.0 * m);
    let (a, b) = ((lo / step).floor() as i64, (hi / step).ceil() as i64);
    (a..=b).map(|i| i as f64 * step).collect()
}
fn compact(v: f64) -> String {
    let a = v.abs();
    let s = if a >= 1e6 { format!("{}M", (a / 1e5).round() / 10.0) } else if a >= 1e3 { format!("{}K", (a / 1e2).round() / 10.0) } else { format!("{a}") };
    format!("{}{s}", if v < 0.0 { "−" } else { "" })
}

fn daily(b: &Book) -> BTreeMap<Ymd, (f64, usize)> {
    let mut d: BTreeMap<Ymd, (f64, usize)> = BTreeMap::new();
    for t in &b.trades { let e = d.entry(kst(t.t_out).0).or_default(); e.0 += t.net(); e.1 += 1; }
    d
}

fn line_chart(d: &BTreeMap<Ymd, (f64, usize)>) -> String {
    let (w, h, l, r, t, b) = (1040.0, 280.0, 64.0, 96.0, 12.0, 28.0);
    let mut sum = 0.0;
    let pts: Vec<(Ymd, f64, f64, usize)> = d.iter().map(|(k, v)| { sum += v.0; (*k, v.0, sum, v.1) }).collect();
    let (first, last) = (date::to_days(pts[0].0) - 1, date::to_days(pts[pts.len() - 1].0));
    let ys = ticks(pts.iter().map(|p| p.2).fold(0.0, f64::min), pts.iter().map(|p| p.2).fold(0.0, f64::max));
    let (lo, hi) = (ys[0], ys[ys.len() - 1]);
    let x = |day: i64| l + (day - first) as f64 / (last - first) as f64 * (w - l - r);
    let y = |v: f64| t + (hi - v) / (hi - lo).max(1.0) * (h - t - b);
    let mut s = format!("<svg viewBox='0 0 {w} {h}' role='img' aria-label='Running total of net profit by day'>");
    for v in &ys {
        s += &format!("<line class='{}' x1='{l}' x2='{}' y1='{2:.1}' y2='{2:.1}'/><text class='tick' x='{3}' y='{4:.1}' text-anchor='end'>{5}</text>",
            if *v == 0.0 { "zero" } else { "grid" }, w - r, y(*v), l - 8.0, y(*v) + 4.0, compact(*v));
    }
    for day in first..=last {
        let d = date::from_days(day);
        if d % 100 == 1 { s += &format!("<text class='tick' x='{:.1}' y='{}' text-anchor='middle'>{}</text>", x(day), h - 8.0, date::iso(d).get(..7).unwrap()); }
    }
    // Profit only changes on days with a sale, so the line holds flat in between.
    let mut path = format!("M{:.1},{:.1}", x(first), y(0.0));
    for p in &pts { path += &format!("H{:.1}V{:.1}", x(date::to_days(p.0)), y(p.2)); }
    s += &format!("<path class='line' d='{path}'/>");
    let e = pts.last().unwrap();
    s += &format!("<circle class='dot' cx='{:.1}' cy='{:.1}' r='4.5'/><text class='end' x='{:.1}' y='{:.1}'>{}</text>", x(last), y(e.2), x(last) + 10.0, y(e.2) + 4.0, won(e.2));
    for (i, p) in pts.iter().enumerate() {
        let c = x(date::to_days(p.0));
        let a = if i == 0 { l } else { (x(date::to_days(pts[i - 1].0)) + c) / 2.0 };
        let z = if i + 1 == pts.len() { w - r } else { (x(date::to_days(pts[i + 1].0)) + c) / 2.0 };
        s += &format!("<g class='hit' tabindex='0' data-tip='{} · {} that day from {} sale{} · running total {}'><rect x='{a:.1}' y='{t}' width='{:.1}' height='{}'/><line class='cross' x1='{c:.1}' x2='{c:.1}' y1='{t}' y2='{}'/><circle class='dot on' cx='{c:.1}' cy='{:.1}' r='4.5'/></g>",
            date::iso(p.0), won(p.1), p.3, if p.3 == 1 { "" } else { "s" }, won(p.2), (z - a).max(1.0), h - t - b, h - b, y(p.2));
    }
    s + "</svg>"
}

fn exit_chart(b: &Book) -> String {
    let mut g: BTreeMap<Exit, Vec<&Trade>> = BTreeMap::new();
    for t in &b.trades { g.entry(t.exit).or_default().push(t); }
    let rows: Vec<(Exit, f64, usize, f64)> = g.into_iter().map(|(e, v)| (e, v.iter().map(|t| t.net()).sum(), v.len(), stats::mean(&v.iter().map(|t| t.pct()).collect::<Vec<_>>()))).collect();
    let (neg, pos) = (rows.iter().map(|r| -r.1).fold(0.0, f64::max), rows.iter().map(|r| r.1).fold(0.0, f64::max));
    let (w, l, r, rh) = (500.0, 104.0, 12.0, 38.0);
    let h = rows.len() as f64 * rh + 8.0;
    // Room for value labels beyond both bar ends.
    let (pn, pp) = (if neg > 0.0 { 92.0 } else { 0.0 }, if pos > 0.0 { 92.0 } else { 0.0 });
    let k = (w - l - r - pn - pp) / (neg + pos).max(1.0);
    let zero = l + pn + neg * k;
    let mut s = format!("<svg viewBox='0 0 {w} {h}' role='img' aria-label='Net profit by how the trade closed'>");
    for (i, (e, v, n, m)) in rows.iter().enumerate() {
        let y = i as f64 * rh + 11.0;
        let len = (v.abs() * k).max(1.0);
        let c = 4f64.min(len);
        let (d, tx, an) = if *v < 0.0 {
            (format!("M{zero:.1},{y}h{:.1}q-{c},0 -{c},{c}v{:.1}q0,{c} {c},{c}h{:.1}z", -(len - c), 20.0 - 2.0 * c, len - c), zero - len - 8.0, "end")
        } else {
            (format!("M{zero:.1},{y}h{:.1}q{c},0 {c},{c}v{:.1}q0,{c} -{c},{c}h{:.1}z", len - c, 20.0 - 2.0 * c, -(len - c)), zero + len + 8.0, "start")
        };
        s += &format!("<g class='row' tabindex='0' data-tip='{0} · {n} trades · {1} · average {2} each'><rect class='pad' x='0' y='{3}' width='{w}' height='{rh}'/><text class='cat' x='{4}' y='{5}' text-anchor='end'>{0}</text><path class='{6}' d='{d}'/><text class='val' x='{tx:.1}' y='{5}' text-anchor='{an}'>{1}</text></g>",
            e.label(), won(*v), pct(*m), y - 9.0, l - 10.0, y + 14.0, if *v < 0.0 { "neg" } else { "pos" });
    }
    s + &format!("<line class='zero' x1='{zero:.1}' x2='{zero:.1}' y1='4' y2='{}'/></svg>", h - 4.0)
}

fn histogram(b: &Book) -> String {
    const EDGE: i64 = 14;
    let mut n = vec![0usize; EDGE as usize]; // 2-point bins from -14% to +14%, tails folded in
    for t in &b.trades { n[((t.pct() * 50.0).floor() as i64 + EDGE / 2).clamp(0, EDGE - 1) as usize] += 1; }
    let (w, h, l, t, bot) = (500.0, 210.0, 34.0, 10.0, 26.0);
    let ys = ticks(0.0, *n.iter().max().unwrap() as f64);
    let hi = *ys.last().unwrap();
    let bw = (w - l) / EDGE as f64;
    let y = |v: f64| t + (hi - v) / hi * (h - t - bot);
    let mut s = format!("<svg viewBox='0 0 {w} {h}' role='img' aria-label='Number of trades by net return'>");
    for v in &ys { s += &format!("<line class='grid' x1='{l}' x2='{w}' y1='{0:.1}' y2='{0:.1}'/><text class='tick' x='{1}' y='{2:.1}' text-anchor='end'>{3}</text>", y(*v), l - 6.0, y(*v) + 4.0, v); }
    for (i, c) in n.iter().enumerate() {
        let a = (i as i64 - EDGE / 2) * 2;
        let x = l + i as f64 * bw;
        let label = if i == 0 { format!("below −{}%", EDGE - 2) } else if i as i64 == EDGE - 1 { format!("above +{}%", EDGE - 2) } else { format!("{a:+}% to {:+}%", a + 2).replace('-', "−") };
        let top = y(*c as f64);
        let r = 4f64.min(h - bot - top);
        s += &format!("<g class='row' tabindex='0' data-tip='{label} · {c} trades'><rect class='pad' x='{x:.1}' y='{t}' width='{bw:.1}' height='{}'/>", h - t - bot);
        if *c > 0 { s += &format!("<path class='{}' d='M{:.1},{}V{:.1}q0,-{r} {r},-{r}h{:.1}q{r},0 {r},{r}V{}z'/>", if a < 0 { "neg" } else { "pos" }, x + 5.0, h - bot, top + r, bw - 10.0 - 2.0 * r, h - bot); }
        s += "</g>";
        if a % 4 == 0 && i > 0 { s += &format!("<text class='tick' x='{x:.1}' y='{}' text-anchor='middle'>{}</text>", h - 8.0, if a == 0 { "0%".into() } else { format!("{a:+}%").replace('-', "−") }); }
    }
    s + "</svg>"
}

fn cell(v: &str, sort: impl std::fmt::Display) -> String { format!("<td class='n' data-v='{sort}'>{v}</td>") }

pub fn html(i: &Input) -> String {
    let (s, b) = (summary(i), i.book);
    let name = |c: &str| i.marks.get(c).map(|m| m.name.as_str()).filter(|n| !n.is_empty()).map(|n| format!("{} <span class='code'>{}</span>", esc(n), esc(c))).unwrap_or_else(|| esc(c));
    let days = daily(b);
    let mut o = String::from(HEAD);
    let span = match (days.keys().next(), days.keys().last()) { (Some(a), Some(z)) => format!("Trades closed {} to {}", date::iso(*a), date::iso(*z)), _ => "No closed trades yet".into() };
    o += &format!("<header><h1>Trading PnL</h1><p>{span}. {}</p></header>", if i.exact { "Prices, fees and taxes as reported by Toss." } else { "<b>Estimate:</b> built from the bot’s records. Stop and target sales use the price when the bot noticed them; fees and tax are assumed at 0.015% a side and 0.20% on sales." });
    o += &format!("<section class='tiles'><div class='hero'><h2>Net realised profit</h2><strong>{}</strong><span>{} before costs</span></div>", won(s.net), won(s.gross));
    o += &format!("<div><h2>Fees and tax</h2><strong>₩{}</strong></div>", group(s.cost));
    o += &format!("<div><h2>Average per trade</h2><strong>{}</strong><span>{}</span></div>", if s.trades > 0 { pct(s.mean_pct) } else { "–".into() },
        if s.trades < 30 { "too few trades to judge" } else if s.t <= -2.0 { "a loss this steady is unlikely to be luck" } else if s.t >= 2.0 { "a gain this steady is unlikely to be luck" } else { "could be luck either way" });
    o += &format!("<div><h2>Trades that made money</h2><strong>{:.0}%</strong><span>{} of {}</span></div>", s.wins as f64 / s.trades.max(1) as f64 * 100.0, s.wins, s.trades);
    o += &format!("<div><h2>Open positions</h2><strong>{}</strong><span>₩{} invested{}</span></div></section>", s.open_pnl.map_or(format!("{} held", b.open.len()), won), group(s.open_cost), if s.open_pnl.is_some() { ", before selling costs" } else { "" });

    let bad = i.checks.iter().filter(|c| !c.ok).count();
    o += &format!("<section><h2>Record checks</h2><p class='sub'>{}</p><ul class='checks'>", if bad == 0 { "Everything agrees.".into() } else { format!("{bad} to review.") });
    for c in i.checks { o += &format!("<li class='{}'><b>{}</b> {}</li>", if c.ok { "ok" } else { "warn" }, if c.ok { "✓ OK" } else { "! Review" }, esc(&c.text)); }
    o += "</ul></section>";

    if s.trades > 0 {
        o += &format!("<section><h2>Running total of net profit</h2><p class='sub'>By the day each trade closed, in KRW</p><div class='wide'>{}</div></section>", line_chart(&days));
        o += &format!("<div class='two'><section><h2>Net profit by how the trade closed</h2><p class='sub'>Inferred from the sale price{}</p>{}</section><section><h2>Trades by net return</h2><p class='sub'>Number of trades in each 2-point band; the end bars hold everything beyond</p>{}</section></div>",
            if i.exact { "" } else { ", so treat as approximate" }, exit_chart(b), histogram(b));
        let mut m: BTreeMap<u32, Vec<&Trade>> = BTreeMap::new();
        for t in &b.trades { m.entry(kst(t.t_out).0 / 100).or_default().push(t); }
        o += "<section><h2>By month</h2><div class='scroll'><table><thead><tr><th>Month</th><th class='n'>Trades</th><th class='n'>Made money</th><th class='n'>Before costs</th><th class='n'>Costs</th><th class='n'>Net</th></tr></thead><tbody>";
        for (k, v) in m {
            let f = |g: fn(&Trade) -> f64| v.iter().map(|t| g(t)).sum::<f64>();
            o += &format!("<tr><td>{}-{:02}</td><td class='n'>{}</td><td class='n'>{:.0}%</td><td class='n'>{}</td><td class='n'>{}</td><td class='n'>{}</td></tr>", k / 100, k % 100, v.len(),
                v.iter().filter(|t| t.net() > 0.0).count() as f64 / v.len() as f64 * 100.0, won(f(|t| t.gross)), group(f(|t| t.cost)), won(f(Trade::net)));
        }
        o += "</tbody></table></div></section>";
    }
    if !b.open.is_empty() {
        o += &format!("<section><h2>Open positions</h2><p class='sub'>{}</p><div class='scroll'><table class='sort'><thead><tr><th>Stock</th><th>Bought</th><th class='n'>Shares</th><th class='n'>Paid</th><th class='n'>Last</th><th class='n'>Profit</th><th class='n'>%</th></tr></thead><tbody>", esc(&i.mark_note));
        for l in &b.open {
            let last = i.marks.get(&l.code).and_then(|m| m.last);
            let p = last.map(|p| (p - l.px) * l.qty as f64);
            o += &format!("<tr><td>{}</td><td data-v='{}'>{}</td>{}{}{}{}{}</tr>", name(&l.code), l.ts, date::iso(kst(l.ts).0), cell(&group(l.qty as f64), l.qty), cell(&group(l.px), l.px),
                cell(&last.map_or("–".into(), group), last.unwrap_or(0.0)), cell(&p.map_or("–".into(), won), p.unwrap_or(0.0)), cell(&last.map_or("–".into(), |x| pct(x / l.px - 1.0)), last.map_or(0.0, |x| x / l.px)));
        }
        o += "</tbody></table></div></section>";
    }
    if s.trades > 0 {
        o += "<section><h2>Every closed trade</h2><p class='sub'><label>Find a stock or exit type <input id='q' type='search'></label></p><div class='scroll tall'><table class='sort' id='trades'><thead><tr><th>Closed (KST)</th><th>Stock</th><th class='n'>Shares</th><th class='n'>Bought at</th><th class='n'>Sold at</th><th class='n'>Days held</th><th>How it closed</th><th class='n'>Net</th><th class='n'>Net %</th></tr></thead><tbody>";
        for t in b.trades.iter().rev() {
            let (d, hm) = kst(t.t_out);
            o += &format!("<tr><td data-v='{}'>{} {hm}</td><td>{}</td>{}{}{}{}<td>{}</td>{}{}</tr>", t.t_out, date::iso(d), name(&t.code), cell(&group(t.qty as f64), t.qty), cell(&group(t.px_in), t.px_in),
                cell(&group(t.px_out), t.px_out), cell(&t.days().to_string(), t.days()), t.exit.label(), cell(&won(t.net()), t.net()), cell(&pct(t.pct()), t.pct()));
        }
        o += "</tbody></table></div></section>";
    }
    o + TAIL
}

const HEAD: &str = "<!DOCTYPE html><html lang='en'><head><meta charset='utf-8'><meta name='viewport' content='width=device-width,initial-scale=1'><title>Trading PnL</title><style>
:root{color-scheme:light dark;--bg:#f6f6f5;--card:#fff;--ink:#191919;--dim:#666;--rule:#e6e6e4;--pos:#257de0;--neg:#dc3c3d;--warn:#fbb315}
@media(prefers-color-scheme:dark){:root{--bg:#111;--card:#191919;--ink:#efefef;--dim:#9c9c9c;--rule:#333;--pos:#338ced;--neg:#eb6263}}
*{box-sizing:border-box}body{margin:0 auto;max-width:1120px;padding:32px 20px 64px;background:var(--bg);color:var(--ink);font:15px/1.5 system-ui,'Segoe UI','Malgun Gothic',sans-serif}
h1{font-size:26px;margin:0}h2{font-size:15px;margin:0;font-weight:600}header p{margin:4px 0 20px;color:var(--dim);max-width:80ch}header b{color:var(--ink)}
section{background:var(--card);border-radius:10px;padding:18px 20px;margin:0 0 14px}.sub{margin:2px 0 12px;color:var(--dim);font-size:13px}
.tiles{display:flex;flex-wrap:wrap;gap:18px 36px;align-items:flex-start}.tiles h2{font-size:13px;font-weight:400;color:var(--dim)}.tiles strong{display:block;font-size:24px;font-weight:600;line-height:1.3}.tiles .hero{flex:1 1 100%}.tiles .hero strong{font-size:48px;line-height:1.15}.tiles span{font-size:13px;color:var(--dim)}
.two{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,420px),1fr));gap:0 14px}
.checks{list-style:none;margin:0;padding:0}.checks li{padding:7px 0 7px 12px;border-left:3px solid var(--rule);margin:0 0 6px}.checks .warn{border-color:var(--warn)}.checks b{display:inline-block;min-width:74px;font-size:13px}
svg{display:block;width:100%;height:auto;overflow:visible}svg text{font:12px system-ui,'Segoe UI',sans-serif;fill:var(--dim)}svg .cat,svg .val,svg .end{font-size:13px;fill:var(--ink)}
.grid{stroke:var(--rule)}.zero{stroke:var(--dim)}.line{fill:none;stroke:var(--pos);stroke-width:2;stroke-linejoin:round}.dot{fill:var(--pos);stroke:var(--card);stroke-width:2}.pos{fill:var(--pos)}.neg{fill:var(--neg)}
.hit rect,.pad{fill:transparent}.hit .cross,.hit .on{opacity:0}.cross{stroke:var(--dim)}.hit:hover .cross,.hit:hover .on,.hit:focus .cross,.hit:focus .on{opacity:1}.row:hover path{opacity:.8}.hit:focus,.row:focus{outline:none}.row:focus-visible .pad{stroke:var(--dim)}
.scroll{overflow:auto}.tall{max-height:560px}table{border-collapse:collapse;width:100%;font-size:14px;white-space:nowrap}th{font-weight:400;color:var(--dim);text-align:left;position:sticky;top:0;background:var(--card)}th,td{padding:7px 12px 7px 0;border-bottom:1px solid var(--rule)}.n{text-align:right;font-variant-numeric:tabular-nums}.n+td:not(.n),.n+th:not(.n){padding-left:16px}.wide{overflow-x:auto}.wide svg{min-width:680px}.sort th button{all:unset;cursor:pointer}.sort th button:hover,.sort th button:focus-visible{color:var(--ink);text-decoration:underline}.code{color:var(--dim);font-size:12px}
input{font:inherit;color:inherit;background:var(--bg);border:1px solid var(--rule);border-radius:6px;padding:4px 8px;margin-left:6px}
#tip{position:fixed;pointer-events:none;display:none;background:var(--ink);color:var(--card);padding:6px 10px;border-radius:6px;font-size:13px;max-width:320px;z-index:9}
@media print{#tip{display:none!important}.tall{max-height:none}}
</style></head><body>";
const TAIL: &str = "<div id='tip' role='status'></div><script>
const tip=document.getElementById('tip');
const show=(e,x,y)=>{tip.textContent=e.dataset.tip;tip.style.display='block';const r=tip.getBoundingClientRect();tip.style.left=Math.max(8,Math.min(x+14,innerWidth-r.width-8))+'px';tip.style.top=Math.max(8,y-r.height-12)+'px'};
document.querySelectorAll('[data-tip]').forEach(e=>{e.addEventListener('pointermove',v=>show(e,v.clientX,v.clientY));e.addEventListener('pointerleave',()=>tip.style.display='none');e.addEventListener('focus',()=>{const r=e.getBoundingClientRect();show(e,r.left+r.width/2,r.top+20)});e.addEventListener('blur',()=>tip.style.display='none')});
document.querySelectorAll('table.sort').forEach(t=>t.querySelectorAll('th').forEach((h,i)=>{const b=document.createElement('button');b.textContent=h.textContent;b.type='button';h.textContent='';h.append(b);b.onclick=()=>{const d=h.getAttribute('aria-sort')==='descending';t.querySelectorAll('th').forEach(x=>x.removeAttribute('aria-sort'));h.setAttribute('aria-sort',d?'ascending':'descending');const v=r=>r.cells[i].dataset.v??r.cells[i].textContent;const rows=[...t.tBodies[0].rows].sort((a,c)=>{const p=v(a),q=v(c),n=p-q;return isNaN(n)?p.localeCompare(q):n});if(!d)rows.reverse();t.tBodies[0].append(...rows)}}));
const q=document.getElementById('q');if(q)q.oninput=()=>{const s=q.value.trim().toLowerCase();document.querySelectorAll('#trades tbody tr').forEach(r=>r.hidden=!(r.cells[1].textContent+' '+r.cells[6].textContent).toLowerCase().includes(s))};
</script></body></html>";

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formatting() {
        assert_eq!(won(-1234567.8), "−₩1,234,568");
        assert_eq!(won(0.2), "₩0");
        assert_eq!(pct(-0.0123), "−1.23%");
        assert_eq!(ticks(-900_000.0, 0.0), vec![-1_000_000.0, -500_000.0, 0.0]);
        assert_eq!(esc("<b>'&"), "&lt;b&gt;&#39;&amp;");
    }
    #[test]
    fn empty_book_still_renders() {
        let (b, m) = (Book::default(), BTreeMap::new());
        let h = html(&Input { book: &b, marks: &m, checks: &[], exact: false, mark_note: String::new() });
        assert!(h.contains("No closed trades yet") && h.ends_with("</html>"));
    }
}
