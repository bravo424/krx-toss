//! In-memory market history: every listed name, including ones later delisted.
use crate::date::Ymd;

/// One session. Prices are the raw traded prices; `af` converts them to a split-adjusted scale.
#[derive(Clone, Copy, Debug)]
pub struct Bar {
    pub o: f32, pub h: f32, pub l: f32, pub c: f32,
    pub vol: f32,
    /// Traded value in KRW.
    pub val: f32,
    pub af: f64,
    /// Net shares bought by foreigners / institutions. NaN when unknown.
    pub fgn: f32,
    pub ins: f32,
}

impl Bar {
    pub const NONE: Bar = Bar { o: f32::NAN, h: f32::NAN, l: f32::NAN, c: f32::NAN, vol: 0.0, val: 0.0, af: 1.0, fgn: f32::NAN, ins: f32::NAN };
    pub fn present(&self) -> bool { self.c > 0.0 }
    pub fn traded(&self) -> bool { self.present() && self.vol > 0.0 && self.o > 0.0 }
    pub fn ao(&self) -> f64 { self.o as f64 * self.af }
    pub fn ah(&self) -> f64 { self.h as f64 * self.af }
    pub fn al(&self) -> f64 { self.l as f64 * self.af }
    pub fn ac(&self) -> f64 { self.c as f64 * self.af }
}

pub struct Series {
    pub code: String,
    pub name: String,
    pub market: String,
    /// Index into `Panel::dates` of `bars[0]`.
    pub start: usize,
    pub bars: Vec<Bar>,
}

impl Series {
    pub fn at(&self, t: usize) -> Option<&Bar> {
        t.checked_sub(self.start).and_then(|i| self.bars.get(i)).filter(|b| b.present())
    }
    pub fn last_t(&self) -> usize { self.start + self.bars.len() - 1 }
    /// Preferred shares have codes that do not end in 0. SPACs trade on trust value, not on signals.
    pub fn is_common(&self) -> bool {
        self.code.ends_with('0') && !self.name.contains("스팩")
    }
}

pub struct Panel {
    pub dates: Vec<Ymd>,
    pub series: Vec<Series>,
}

#[derive(Clone, Copy)]
pub struct Universe { pub size: usize, pub min_price: f32, pub min_history: usize }
impl Default for Universe {
    fn default() -> Self { Universe { size: 200, min_price: 1000.0, min_history: 61 } }
}

impl Panel {
    /// The most-traded names over the 20 sessions ending at `t`, using only data known at `t`.
    pub fn universe(&self, t: usize, u: &Universe) -> Vec<usize> {
        let mut v: Vec<(f64, usize)> = self.series.iter().enumerate().filter_map(|(k, s)| {
            let b = s.at(t)?;
            let i = t - s.start;
            if !s.is_common() || !b.traded() || b.c < u.min_price || i + 1 < u.min_history { return None; }
            Some((s.bars[i - 19..=i].iter().map(|b| b.val as f64).sum::<f64>(), k))
        }).collect();
        v.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        v.truncate(u.size);
        v.into_iter().map(|x| x.1).collect()
    }

    /// Would a buy at the open of session `t` plausibly fill? False for halts and locked limit-up opens.
    pub fn buyable(&self, k: usize, t: usize) -> bool {
        let s = &self.series[k];
        match (t.checked_sub(1).and_then(|p| s.at(p)), s.at(t)) {
            (Some(p), Some(b)) => b.traded() && b.ao() / p.ac() - 1.0 < 0.28,
            _ => false,
        }
    }
}
