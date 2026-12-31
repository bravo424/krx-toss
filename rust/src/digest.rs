//! Daily, weekly and monthly e-mail reports, in Korean. Plain tables only: mail apps drop charts.
use crate::date::{self, Ymd};
use crate::pnl::{kst, Book};
use crate::report::{group, won, Mark};
use crate::stats;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind { Daily, Weekly, Monthly }
impl Kind {
    pub fn label(self) -> &'static str { match self { Kind::Daily => "일간", Kind::Weekly => "주간", Kind::Monthly => "월간" } }
    pub fn start(self, day: Ymd) -> Ymd {
        match self {
            Kind::Daily => day,
            Kind::Weekly => date::from_days(date::to_days(day) - (date::to_days(day) + 3).rem_euclid(7)),
            Kind::Monthly => day / 100 * 100 + 1,
        }
    }
}

/// Reports due after session `day`, given the next session: the last one of a week or month gets more.
pub fn due(day: Ymd, next: Ymd) -> Vec<Kind> {
    let mut v = vec![Kind::Daily];
    if Kind::Weekly.start(day) != Kind::Weekly.start(next) { v.push(Kind::Weekly); }
    if day / 100 != next / 100 { v.push(Kind::Monthly); }
    v
}

pub struct Real<'a> { pub book: &'a Book, pub exact: bool, pub marks: &'a BTreeMap<String, Mark>, pub mismatch: Option<String> }
#[derive(Default)]
pub struct Paper { pub id: String, /// (day, account value, fraction below the high)
    pub equity: Vec<(Ymd, f64, f64)>, /// (day, code, net KRW, net fraction, reason)
    pub trades: Vec<(Ymd, String, f64, f64, String)>, pub capital: f64, pub halted: bool,
    /// Average net trade and its spread in the final test.
    pub expect: Option<(f64, f64)> }
#[derive(Default)]
pub struct Research { pub total: usize, pub tried: usize, pub passed: Vec<String>, pub holdouts: Vec<String>, pub approved: Vec<String> }

/// Go-live conditions, fixed before any result is known. `Some(false)` fails; `None` is not ready yet.
pub fn checklist(p: Option<&Paper>) -> Vec<(String, Option<bool>)> {
    let Some(p) = p else { return vec![("최종 검증을 통과한 전략이 아직 없음".into(), None)] };
    let (days, n) = (p.equity.len(), p.trades.len());
    let x: Vec<f64> = p.trades.iter().map(|t| t.3).collect();
    let worst = p.equity.iter().map(|e| e.2).fold(0.0, f64::max);
    let ready = |ok: bool| if ok { Some(true) } else { None };
    vec![
        ("잠가둔 데이터로 한 최종 검증 통과".into(), Some(true)),
        (format!("모의매매 40거래일 이상 (현재 {days}일)"), ready(days >= 40)),
        (format!("모의 거래 30건 이상 (현재 {n}건)"), ready(n >= 30)),
        match p.expect {
            Some((m, s)) if n >= 30 => {
                let low = m - 2.0 * s / (n as f64).sqrt();
                (format!("평균 수익률이 예상 범위 안 (실제 {:+.2}%, 하한 {:+.2}%)", stats::mean(&x) * 100.0, low * 100.0), Some(stats::mean(&x) >= low))
            }
            _ => ("평균 수익률이 예상 범위 안 (30건부터 판단)".into(), None),
        },
        // Being "within range" can still mean losing money; do not go live on a losing paper record.
        ("모의매매 순손익이 플러스".into(), if n >= 30 { Some(p.trades.iter().map(|t| t.2).sum::<f64>() > 0.0) } else { None }),
        (format!("고점 대비 최대 손실 5% 미만 (현재 최대 {:.1}%)", worst * 100.0), Some(worst < 0.05)),
    ]
}

fn esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }
fn pct(v: f64) -> String { format!("{}{:.2}%", if v < 0.0 { "−" } else { "+" }, v.abs() * 100.0) }
fn table(head: &[&str], rows: &[Vec<String>]) -> String {
    let c = |i: usize| format!("padding:6px 10px 6px 0;border-bottom:1px solid #ddd;text-align:{}", if i == 0 { "left" } else { "right" });
    let mut o = String::from("<table style='border-collapse:collapse;font-size:14px;margin:4px 0 8px'><tr>");
    for (i, h) in head.iter().enumerate() { o += &format!("<th style='{};font-weight:normal;color:#666'>{h}</th>", c(i)); }
    o += "</tr>";
    for r in rows { o += "<tr>"; for (i, v) in r.iter().enumerate() { o += &format!("<td style='{}'>{v}</td>", c(i)); } o += "</tr>"; }
    o + "</table>"
}
fn h(s: &str) -> String { format!("<h2 style='font-size:17px;margin:24px 0 4px'>{s}</h2>") }
fn para(s: &str) -> String { format!("<p style='margin:4px 0'>{s}</p>") }

/// Returns the subject and the HTML body.
pub fn build(kind: Kind, day: Ymd, real: Option<&Real>, paper: Option<&Paper>, res: &Research) -> (String, String) {
    let from = kind.start(day);
    let span = if from == day { date::iso(day) } else { format!("{} ~ {}", date::iso(from), date::iso(day)) };
    let mut todo: Vec<String> = vec![];
    let mut b = String::new();
    let name = |r: &Real, c: &str| r.marks.get(c).map(|m| m.name.clone()).filter(|n| !n.is_empty()).map_or(esc(c), |n| format!("{} {}", esc(&n), esc(c)));

    b += &h("실제 계좌");
    let mut head = String::from("실제 계좌 기록 없음");
    match real {
        None => b += &para("거래 기록을 읽지 못했습니다."),
        Some(r) => {
            let t: Vec<_> = r.book.trades.iter().filter(|t| (from..=day).contains(&kst(t.t_out).0)).collect();
            let net: f64 = t.iter().map(|t| t.net()).sum();
            head = format!("실현 {}", won(net));
            b += &para(&format!("실현 손익 <b>{}</b> ({}건 매도, {}건 수익, 비용 ₩{})", won(net), t.len(), t.iter().filter(|t| t.net() > 0.0).count(), group(t.iter().map(|t| t.cost).sum())));
            b += &para(&format!("전체 누적 실현 손익 {}{}", won(r.book.trades.iter().map(|t| t.net()).sum()), if r.exact { "" } else { " (추정치)" }));
            if !t.is_empty() {
                let mut t = t;
                t.sort_by(|a, b| a.net().total_cmp(&b.net()));
                // A month can hold hundreds of trades; the extremes are what is worth reading.
                let pick: Vec<_> = if t.len() > 10 { t[..5].iter().chain(&t[t.len() - 5..]).collect() } else { t.iter().collect() };
                if t.len() > 10 { b += &para("손실과 수익이 가장 큰 5건씩"); }
                b += &table(&["종목", "매도일", "수량", "순손익", "수익률"], &pick.iter().map(|t| vec![name(r, &t.code), date::iso(kst(t.t_out).0), group(t.qty as f64), won(t.net()), pct(t.pct())]).collect::<Vec<_>>());
            }
            if r.book.open.is_empty() { b += &para("보유 종목 없음"); } else {
                b += &para(&format!("보유 {}종목", r.book.open.len()));
                b += &table(&["종목", "수량", "매입가", "현재가", "평가손익", "수익률"], &r.book.open.iter().map(|l| {
                    let p = r.marks.get(&l.code).and_then(|m| m.last);
                    vec![name(r, &l.code), group(l.qty as f64), group(l.px), p.map_or("–".into(), group), p.map_or("–".into(), |p| won((p - l.px) * l.qty as f64)), p.map_or("–".into(), |p| pct(p / l.px - 1.0))]
                }).collect::<Vec<_>>());
            }
            match &r.mismatch { Some(m) => todo.push(format!("거래 기록과 토스 잔고가 다릅니다: {}", esc(m))), None => b += &para("거래 기록과 토스 잔고가 일치합니다.") }
        }
    }

    b += &h("모의매매");
    match paper {
        None => b += &para("시작 전입니다. 최종 검증을 통과한 전략이 생기면 시작합니다."),
        Some(p) => {
            let before = p.equity.iter().rev().find(|e| e.0 < from).map_or(p.capital, |e| e.1);
            let now = p.equity.last().filter(|e| e.0 >= from);
            match now {
                Some(e) => b += &para(&format!("계좌 ₩{} (기간 {}), 고점 대비 {:.1}% 아래", group(e.1), pct(e.1 / before - 1.0), e.2 * 100.0)),
                None => todo.push("이 기간에 모의매매 기록이 없습니다. 프로그램이 실행됐는지 확인해 주세요.".into()),
            }
            let t: Vec<_> = p.trades.iter().filter(|t| (from..=day).contains(&t.0)).collect();
            b += &para(&format!("전략 {}, 매도 {}건, 순손익 {}", esc(&p.id), t.len(), won(t.iter().map(|t| t.2).sum())));
            if p.halted { todo.push("모의 계좌가 고점 대비 −10%에 닿아 멈췄습니다. 재개할지 정해 주세요.".into()); }
            if let (Some((m, s)), n @ 30..) = (p.expect, p.trades.len()) {
                if stats::mean(&p.trades.iter().map(|t| t.3).collect::<Vec<_>>()) < m - 2.0 * s / (n as f64).sqrt() { todo.push("모의매매 성과가 예상 범위보다 낮습니다. 전략 교체를 검토할 때입니다.".into()); }
            }
        }
    }

    if kind != Kind::Daily {
        b += &h("리서치");
        b += &para(&format!("새로 검증한 아이디어 {}개 (누적 {}개), 백테스트 통과 {}개, 최종 검증 {}개, 승인 {}개", res.tried, res.total, res.passed.len(), res.holdouts.len(), res.approved.len()));
        for (l, v) in [("백테스트 통과", &res.passed), ("승인", &res.approved)] { for x in v { b += &para(&format!("· {l}: {}", esc(x))); } }
        b += &h("실거래 시작 조건");
        let c = checklist(paper);
        for (s, ok) in &c { b += &para(&format!("[{}] {s}", match ok { Some(true) => "충족", Some(false) => "미달", None => "대기" })); }
        let all = c.iter().all(|x| x.1 == Some(true));
        b += &para(if all { "<b>모든 조건을 충족했습니다. 시작 여부는 직접 결정하시면 됩니다.</b>" } else { "아직 시작할 때가 아닙니다." });
        if all { todo.push("실거래 시작 조건을 모두 충족했습니다. 시작 여부를 정해 주세요.".into()); }
    }

    let top = if todo.is_empty() { para("결정하실 일은 없습니다.") } else { format!("<ul style='margin:4px 0;padding-left:20px'>{}</ul>", todo.iter().map(|t| format!("<li>{t}</li>")).collect::<String>()) };
    let title = format!("[SRA {}] {span} {head}{}", kind.label(), if todo.is_empty() { String::new() } else { format!(" · 확인 {}건", todo.len()) });
    (title, format!("<div style=\"font-family:'Malgun Gothic','Apple SD Gothic Neo',sans-serif;font-size:15px;line-height:1.5;color:#191919;max-width:680px\"><h1 style='font-size:21px;margin:0'>{} 보고서</h1>{}{}{top}{b}</div>", kind.label(), para(&span), h("확인할 일")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schedule_follows_real_sessions() {
        assert_eq!(due(20270104, 20270105), vec![Kind::Daily]);
        assert_eq!(due(20270108, 20270111), vec![Kind::Daily, Kind::Weekly]);
        // Friday and month-end; and a week cut short by a holiday (Thursday, next session Monday).
        assert_eq!(due(20270129, 20270201), vec![Kind::Daily, Kind::Weekly, Kind::Monthly]);
        assert_eq!(due(20270204, 20270210), vec![Kind::Daily, Kind::Weekly]);
        assert_eq!(Kind::Weekly.start(20270108), 20270104);
        assert_eq!(Kind::Weekly.start(20270104), 20270104);
    }
    #[test]
    fn checklist_needs_time_and_results_near_expectation() {
        let mut p = Paper { equity: (0..40).map(|i| (20270104 + i, 1e6, 0.01)).collect(), trades: (0..36).map(|_| (20270104, "A".into(), 1.0, 0.002, "time".into())).collect(), expect: Some((0.004, 0.06)), ..Default::default() };
        assert!(checklist(Some(&p)).iter().all(|c| c.1 == Some(true)));
        for t in &mut p.trades { t.3 = -0.02; } // floor is 0.4% - 2 x 6% / 6 = -1.6%
        assert_eq!(checklist(Some(&p))[3].1, Some(false));
        for t in &mut p.trades { t.2 = -1.0; }
        assert_eq!(checklist(Some(&p))[4].1, Some(false));
        p.trades.truncate(29);
        assert_eq!(checklist(Some(&p))[3].1, None);
        assert_eq!(checklist(None)[0].1, None);
    }
}
