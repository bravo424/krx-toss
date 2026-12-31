# sra-krx

Rust research core for trading Korean stocks with your own capital. It downloads history, tests ideas and
decides whether one has earned a place in paper trading. **It cannot send orders**: no order code exists here.

This is software, not investment advice.

## Start (Windows PowerShell)

Needs Rust (`rustup`) and nothing else. There are no third-party packages; downloads go through Windows' own `curl.exe`.

```powershell
cd rust
cargo test --release      # about a minute
cargo build --release
.\target\release\sra demo # finds a planted edge, finds nothing in noise
```

### 1. Market data (KRX, free)

1. Sign up at https://openapi.krx.co.kr and request a key (인증키 신청).
2. Apply separately for each service (API 이용신청): **유가증권 일별매매정보** and **코스닥 일별매매정보**. The key alone returns 401.
3. Save the key in `config\krx_key.txt`. `config\` and `data\` are ignored by git.

```powershell
.\target\release\sra fetch-krx --key-file config\krx_key.txt --from 20160104
.\target\release\sra check
```

Roughly 5,700 calls against a limit of 10,000 a day; at least 25 minutes. It resumes where it stopped.
KRX terms allow non-commercial use only and forbid passing the data on. Read them and decide whether your use fits.

### 2. Foreign and institution flow (Toss)

```powershell
.\target\release\sra fetch-flow --creds ..\config\creds.csv --from 20230102
```

This PC's public IP must be on the Toss allowlist. Run it while the Python bot is off: both use the same key and rate limits.
How far back Toss keeps flow is not documented; `check` shows what arrived.

### 3. Look for an edge

```powershell
.\target\release\sra scan                              # 14 factors x 3 holding periods x 2 directions
.\target\release\sra backtest --signal bot             # the Python bot's rules, honestly simulated
.\target\release\sra backtest --signal ret5:low --hold 5 --stop 0 --take 0 --lock 0
.\target\release\sra holdout  --signal ...             # only after `backtest` passes, and only once
```

## Everyday use

```powershell
powershell -ExecutionPolicy Bypass -File update.ps1
```

Gets the latest code, rebuilds, downloads new Toss trades (and KRX prices once `config\krx_key.txt` exists), then opens the report.

## Paper trading

```powershell
.\target\release\sra paper --signal S --creds ..\config\creds.csv --capital N
```

Runs one session: prepares at 08:30 KST, makes its opening trades one minute after the open, checks prices about every
15 seconds and stops at the close. It uses real prices and pretend orders, skips market holidays, and can be restarted
at any time. It needs price history up to the previous session; without it, it buys nothing and only manages what it
holds. Only a strategy that has passed `holdout` can run. `--rehearsal` tries out the machinery with any signal, in a
separate account whose results are not evidence.

Account limits are fixed in `src/risk.rs`:

| Limit | What happens |
|---|---|
| 70% in stocks, 10% in one stock | no larger position is opened |
| 2% loss in a day | no buying that day or the next session (buying only happens at the open) |
| 5% below the account's high | new positions are halved |
| 10% below the account's high | everything is sold and trading stays off until a person decides otherwise |

`sra paper-cash --amount N` adds money without counting it as profit.

## Alerts and e-mail reports

1. Copy `notify.example.txt` to `config\notify.txt` and fill it in. Gmail needs an app password, not your normal one.
2. `.\target\release\sra notify-test` sends one test alert and one test e-mail.
3. `powershell -ExecutionPolicy Bypass -File register-reports.ps1` schedules the reports for 15:45 KST on weekdays.

Telegram carries what needs attention now: opening trades, sales, limits being hit, missing prices. E-mail carries the
daily report, plus the weekly and monthly ones after the last session of the week or month. Those two add the research
record and a fixed checklist for going live. Copies are kept in `data\mail`. If the PC is off, nothing is sent, so a
missing daily report is itself a warning.

## Profit report

```powershell
.\target\release\sra pnl --db ..\data\blotter.sqlite
ii data\pnl\report.html
```

It rebuilds every trade from the bot's fills instead of trusting the bot's totals: practice trades are removed, and
share mergers booked as sales are repaired. These figures are estimates, because the bot does not record real fees or
the real price of stop and target sales. For the real ones, fetch them from Toss first (read-only), then run `pnl` again:

```powershell
.\target\release\sra fetch-trades --creds ..\config\creds.csv --from 20260801
```

That also compares the records with your actual holdings. If any of the bot's purchases are missing
from the download, the report says so and falls back to the estimate. The report stays on this PC; `data\` is ignored by git.
Toss lists every order on the account, so trades you made yourself in the app are included.

## How an idea is judged

- The last 30% of history is locked. `holdout` opens it once per strategy.
- Every idea tried goes in `data\ledger.csv`. More ideas means a higher bar for the next one.
- To pass, a strategy must: make money after costs, have 100+ trades, reach t >= 3, keep a deflated Sharpe of 0.95,
  beat an equal-weight universe, survive doubled costs, and be positive in both halves.
- Costs: 0.015% commission per side, 0.20% sell tax, one tick of slippage per side. The 2026 tax is applied to all years.

## What changed from the Python backtester

| | Python | Rust |
|---|---|---|
| Universe | today's popular names, applied to the past | rebuilt daily; includes delisted names |
| Stop on the entry day | not checked | checked |
| Gap through the stop | filled at the stop price | filled at the open |
| Splits and mergers | whatever the feed adjusts | adjusted from KRX base prices |
| Halts and limit-up opens | bought normally | cannot be bought |
| Accepting a change | beats the baseline, even if both lose | must pass every check above |

`tools\parity.py` runs the original engine and an exact Rust port of it on the same data and compares every trade:
`python tools\parity.py .. target\release\sra.exe` (needs the Python package's dependencies and numpy).

## Known limits

- Daily bars. When the stop and target both trade in one day, the stop is assumed to come first.
- Delisted positions are assumed to lose 50%.
- Fills assume your size does not move the price.
- Same-day flow is provisional until the evening. Compute signals after about 18:00 KST, not at 15:45.
