//! KRX tick sizes and trading costs.

/// KRX price tick in KRW (common shares).
pub fn tick(price: i64) -> i64 {
    match price {
        p if p < 2_000 => 1,
        p if p < 5_000 => 5,
        p if p < 20_000 => 10,
        p if p < 50_000 => 50,
        p if p < 200_000 => 100,
        p if p < 500_000 => 500,
        _ => 1_000,
    }
}

/// Rates are parts per million of traded value.
#[derive(Debug, Clone, Copy)]
pub struct Costs {
    pub commission_ppm: i64,
    /// Transaction tax (incl. rural surcharge), charged on sells only.
    pub sell_tax_ppm: i64,
    pub slippage_ticks: i64,
}

impl Costs {
    /// 2026 rates: 0.015% commission each way, 0.20% sell tax, one tick of slippage per side.
    pub const Y2026: Costs = Costs { commission_ppm: 150, sell_tax_ppm: 2000, slippage_ticks: 1 };

    pub fn doubled(self) -> Costs {
        Costs {
            commission_ppm: self.commission_ppm * 2,
            sell_tax_ppm: self.sell_tax_ppm * 2,
            slippage_ticks: self.slippage_ticks * 2,
        }
    }
    pub fn buy(&self) -> f64 {
        self.commission_ppm as f64 / 1e6
    }
    pub fn sell(&self) -> f64 {
        (self.commission_ppm + self.sell_tax_ppm) as f64 / 1e6
    }
    /// Slippage for one side as a fraction of price.
    pub fn slip(&self, raw_price: f64) -> f64 {
        self.slippage_ticks as f64 * tick(raw_price as i64) as f64 / raw_price
    }
    /// Full cost of buying and selling once near `raw_price`, as a fraction.
    pub fn round_trip(&self, raw_price: f64) -> f64 {
        self.buy() + self.sell() + 2.0 * self.slip(raw_price)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tick_bands() {
        for (p, t) in [(1999, 1), (2000, 5), (4999, 5), (5000, 10), (20000, 50), (50000, 100), (200000, 500), (500000, 1000)] {
            assert_eq!(tick(p), t, "price {p}");
        }
    }
    #[test]
    fn cheap_names_cost_more() {
        let c = Costs::Y2026;
        assert!((c.buy() + c.sell() - 0.0023).abs() < 1e-12);
        // At 2,000 KRW one tick is 0.25%, so slippage alone doubles the cost.
        assert!(c.round_trip(2000.0) > 0.007);
        assert!(c.round_trip(199_000.0) < 0.0034);
    }
}
