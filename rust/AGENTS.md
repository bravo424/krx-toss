# Rules for agents working in this repository

**Everyone**
- Never read, print or copy anything in `config/` or any `creds*.csv`.
- Never edit or delete `data/ledger.csv` or `data/holdout_from.txt`. Lost history makes every later result look better than it is.
- Never loosen the limits in `src/risk.rs`, the gate, the cost model or the holdout to make something pass. Only the owner changes those.
- No order-sending code in this repository.

**Quant researcher** - finds signals
1. State why an edge should exist and who is on the other side of the trade, before running anything.
2. Add the factor to `src/factors.rs`; use only data up to session `t`. Extend `no_lookahead` in `tests/lab.rs` to cover it.
3. Run `scan`, then `backtest`. Report failures as plainly as successes, including the number of ideas tried.
4. Do not tune stops and targets on an idea that loses money. "Less bad than the baseline" is a rejection.

**Quant developer** - builds the engine and the PnL app
- `cargo test --release` must pass. Any change to fills or costs needs a test with a hand-worked number.
- The PnL report is private. Never commit it, publish it or quote its figures in this public repository.
- `legacy.rs` is a frozen reference. Do not improve it.

**Trading operations** - runs what has been approved
- `--rehearsal` results are never evidence for a strategy.
- Only strategies that passed `backtest` and `holdout`, on paper first. Going live is always the owner's decision.
- If broker holdings and local records disagree, stop and report. Do not book a sale to make them match.
