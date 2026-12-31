//! KRX research core: market data, cost model, backtests and the evidence gate.
//! There is deliberately no order-sending code anywhere in this crate.
pub mod date;
pub mod digest;
pub mod engine;
pub mod factors;
pub mod http;
pub mod json;
pub mod krx;
pub mod ledger;
pub mod legacy;
pub mod market;
pub mod notify;
pub mod panel;
pub mod paper;
pub mod pnl;
pub mod report;
pub mod risk;
pub mod rng;
pub mod sqlite;
pub mod stats;
pub mod synth;
pub mod toss;

pub type Res<T> = Result<T, String>;
