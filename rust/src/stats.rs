//! Statistics used by the evidence gate.

pub fn mean(x: &[f64]) -> f64 {
    if x.is_empty() { 0.0 } else { x.iter().sum::<f64>() / x.len() as f64 }
}

fn central(x: &[f64], k: i32) -> f64 {
    let m = mean(x);
    x.iter().map(|v| (v - m).powi(k)).sum::<f64>() / x.len().max(1) as f64
}

pub fn sd(x: &[f64]) -> f64 {
    central(x, 2).sqrt()
}

/// Newey-West t-statistic of the mean. Overlapping holding periods need `lag >= horizon - 1`.
pub fn nw_t(x: &[f64], lag: usize) -> f64 {
    let n = x.len();
    if n < 10 {
        return 0.0;
    }
    let m = mean(x);
    let e: Vec<f64> = x.iter().map(|v| v - m).collect();
    let mut s = e.iter().map(|v| v * v).sum::<f64>();
    for l in 1..=lag.min(n - 1) {
        let g: f64 = (l..n).map(|i| e[i] * e[i - l]).sum();
        s += 2.0 * (1.0 - l as f64 / (lag as f64 + 1.0)) * g;
    }
    if s <= 0.0 { 0.0 } else { m / (s.sqrt() / n as f64) }
}

pub fn cdf(x: f64) -> f64 {
    // Abramowitz-Stegun 7.1.26, adequate to ~1e-7.
    let z = x.abs() / std::f64::consts::SQRT_2;
    let t = 1.0 / (1.0 + 0.3275911 * z);
    let p = t * (0.254829592 + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429))));
    let erf = 1.0 - p * (-z * z).exp();
    if x >= 0.0 { 0.5 * (1.0 + erf) } else { 0.5 * (1.0 - erf) }
}

pub fn inv_cdf(p: f64) -> f64 {
    let (mut lo, mut hi) = (-10.0, 10.0);
    for _ in 0..80 {
        let m = 0.5 * (lo + hi);
        if cdf(m) < p { lo = m } else { hi = m }
    }
    0.5 * (lo + hi)
}

pub fn sharpe_ann(daily: &[f64]) -> f64 {
    let s = sd(daily);
    if s == 0.0 { 0.0 } else { mean(daily) / s * 245f64.sqrt() }
}

pub fn max_drawdown(equity: &[f64]) -> f64 {
    let (mut peak, mut dd) = (f64::MIN, 0.0f64);
    for &e in equity {
        peak = peak.max(e);
        dd = dd.max(1.0 - e / peak);
    }
    dd
}

/// Deflated Sharpe ratio (Bailey & Lopez de Prado): the probability that the true Sharpe is
/// above what the best of `trials` worthless strategies would show by luck.
/// `trial_var` is the variance of per-day Sharpe across trials; it is floored at 1/T.
pub fn deflated_sharpe(daily: &[f64], trials: usize, trial_var: f64) -> f64 {
    let t = daily.len() as f64;
    let s = sd(daily);
    if t < 30.0 || s == 0.0 {
        return 0.0;
    }
    let sr = mean(daily) / s;
    let skew = central(daily, 3) / s.powi(3);
    let kurt = central(daily, 4) / s.powi(4);
    let n = trials.max(1) as f64;
    let sr0 = if trials <= 1 {
        0.0
    } else {
        const G: f64 = 0.5772156649;
        trial_var.max(1.0 / t).sqrt()
            * ((1.0 - G) * inv_cdf(1.0 - 1.0 / n) + G * inv_cdf(1.0 - 1.0 / (n * std::f64::consts::E)))
    };
    let den = (1.0 - skew * sr + (kurt - 1.0) / 4.0 * sr * sr).max(1e-9).sqrt();
    cdf((sr - sr0) * (t - 1.0).sqrt() / den)
}

/// Average ranks (ties shared), used for rank correlation.
pub fn ranks(x: &[f64]) -> Vec<f64> {
    let mut ix: Vec<usize> = (0..x.len()).collect();
    ix.sort_by(|&a, &b| x[a].total_cmp(&x[b]));
    let mut r = vec![0.0; x.len()];
    let mut i = 0;
    while i < ix.len() {
        let mut j = i;
        while j + 1 < ix.len() && x[ix[j + 1]] == x[ix[i]] {
            j += 1;
        }
        for k in i..=j {
            r[ix[k]] = (i + j) as f64 / 2.0;
        }
        i = j + 1;
    }
    r
}

pub fn corr(a: &[f64], b: &[f64]) -> f64 {
    let (ma, mb, sa, sb) = (mean(a), mean(b), sd(a), sd(b));
    if sa == 0.0 || sb == 0.0 {
        return 0.0;
    }
    a.iter().zip(b).map(|(x, y)| (x - ma) * (y - mb)).sum::<f64>() / a.len() as f64 / sa / sb
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::Rng;
    #[test]
    fn normal_functions() {
        assert!((cdf(1.959964) - 0.975).abs() < 1e-5);
        assert!((inv_cdf(0.975) - 1.959964).abs() < 1e-3);
    }
    #[test]
    fn overlap_inflates_naive_t() {
        let mut r = Rng(1);
        let e: Vec<f64> = (0..3000).map(|_| r.normal() + 0.03).collect();
        let o: Vec<f64> = e.windows(20).map(|w| w.iter().sum()).collect();
        assert!(nw_t(&o, 0).abs() > 2.5 * nw_t(&o, 19).abs());
    }
    #[test]
    fn best_of_many_random_strategies_is_not_skill() {
        let mut r = Rng(7);
        let runs: Vec<Vec<f64>> = (0..100).map(|_| (0..750).map(|_| r.normal() * 0.01).collect()).collect();
        let srs: Vec<f64> = runs.iter().map(|x| mean(x) / sd(x)).collect();
        let b = (0..100).max_by(|&i, &j| srs[i].total_cmp(&srs[j])).unwrap();
        let var = sd(&srs).powi(2);
        assert!(deflated_sharpe(&runs[b], 1, 0.0) > 0.95, "naively it looks significant");
        assert!(deflated_sharpe(&runs[b], 100, var) < 0.95, "deflated it does not");
    }
    #[test]
    fn ranks_share_ties() {
        assert_eq!(ranks(&[3.0, 1.0, 1.0]), vec![2.0, 0.5, 0.5]);
    }
}
