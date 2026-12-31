//! Fake market used to test the lab itself: it must find a planted edge and find nothing in noise.
use crate::date;
use crate::panel::{Bar, Panel, Series};
use crate::rng::Rng;

/// `edge`: extra intraday return per unit of past-5-day loss (0 = pure noise).
pub fn market(seed: u64, names: usize, days: usize, edge: f64) -> Panel {
    let mut r = Rng(seed);
    let mut dates = vec![];
    let mut d = date::to_days(20180102);
    while dates.len() < days {
        if !date::is_weekend(date::from_days(d)) { dates.push(date::from_days(d)); }
        d += 1;
    }
    let mkt: Vec<f64> = (0..days).map(|_| r.normal() * 0.009).collect();
    let series = (0..names).map(|k| {
        let mut c = 20_000.0 + 80_000.0 * r.unit();
        let mut hist = vec![0.0f64; 5];
        let life = if k % 25 == 24 { days * 2 / 3 } else { days };
        let bars = (0..life).map(|t| {
            let past: f64 = hist[hist.len() - 5..].iter().sum();
            let gap = 0.006 * r.normal() + mkt[t] * 0.4;
            let o = c * (1.0 + gap);
            // Walk the price minute by minute. Deriving the high and low from the open and close
            // alone would hide days that touch a stop and recover, and make tight stops look good.
            const N: usize = 390;
            let drift = (mkt[t] * 0.6 - edge * past) / N as f64;
            let (mut x, mut top, mut bottom) = (0.0f64, 0.0f64, 0.0f64);
            for _ in 0..N {
                x += drift + 0.018 / (N as f64).sqrt() * r.normal();
                top = top.max(x);
                bottom = bottom.min(x);
            }
            let intra = x;
            let (cl, hi, lo) = ((o * (1.0 + x)).max(1000.0), (o * (1.0 + top)).max(1000.0), (o * (1.0 + bottom)).max(1000.0));
            hist.push(gap + intra - mkt[t]);
            c = cl;
            let vol = 1e5 * (1.0 + r.unit());
            Bar { o: o as f32, h: hi as f32, l: lo as f32, c: cl as f32, vol: vol as f32, val: (vol * cl) as f32, af: 1.0,
                fgn: (vol * 0.1 * r.normal()) as f32, ins: (vol * 0.1 * r.normal()) as f32 }
        }).collect();
        Series { code: format!("{:05}0", k), name: format!("S{k}"), market: "KOSPI".into(), start: 0, bars }
    }).collect();
    Panel { dates, series }
}
