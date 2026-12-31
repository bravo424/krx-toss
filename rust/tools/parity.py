"""Run the original Python backtester and the Rust port on the same fake market and compare every trade.
Usage: python tools/parity.py <krx-toss-trading folder> <sra binary> [seeds]"""
import random, subprocess, sys, tempfile
from datetime import date, timedelta
from decimal import Decimal as D
import numpy as np
from pathlib import Path
sys.path.insert(0, str(Path(sys.argv[1]) / "src"))
from krx_toss.backtest.engine import SymbolHistory, run_backtest
from krx_toss.cost.model import CostModel
from krx_toss.strategy.features import Candle, CreditDay, FlowDay
from krx_toss.strategy.risk import RiskLimits
from krx_toss.toss.decimal_utils import krx_tick_size

STRAT = {"signal": dict(flow_lookback_sessions=2, require_both_flows=False, ma_window=20, min_20d_return=-0.06, max_3d_return=0.20,
         credit_lookback=20, max_credit_vs_avg=2.0, kospi_skip_1d_return=-0.08, reversal_always=True, reversal_min_1d=-0.015, reversal_max_1d=-0.15),
         "exit": dict(take_profit=0.08, lock_profit=0.06, stop_loss=0.04),
         "risk": dict(max_positions=12, position_nav_pct=0.08, cash_buffer_pct=0.15, per_name_risk_pct=0.025, max_notional_per_name=5000000000),
         "cost": dict(fallback_commission_rate=0.00015, stt=dict(KOSPI=0.002, KOSDAQ=0.002))}

def world(seed, names=40, days=200):
    r = random.Random(seed); g = np.random.default_rng(seed); ds = []; d = date(2026, 1, 5)
    while len(ds) < days:
        if d.weekday() < 5: ds.append(d.isoformat())
        d += timedelta(days=1)
    mk = [r.gauss(0, .012) for _ in ds]; k = 2500.0; kospi = []
    for x, m in zip(ds, mk): k *= 1 + m; kospi.append((x, k))
    snap = lambda p: int(max(1, round(p / float(krx_tick_size(D(int(p)))))) * krx_tick_size(D(int(p))))
    H = {}
    for i in range(names):
        c = r.choice([1500, 4000, 12000, 45000, 150000, 400000]) * r.uniform(.7, 1.3); cs = []; fl = []; cr = []; bal = 1000
        for j, x in enumerate(ds):
            if r.random() < .01: continue
            o = snap(c * (1 + r.gauss(0, .012))); path = np.cumsum(mk[j] / 390 + g.normal(0, .025 / 390 ** .5, 390))
            cl, hi, lo = (snap(max(.1, 1 + float(v)) * o) for v in (path[-1], path.max(), path.min()))
            cs.append(Candle(x + "T00:00:00", D(o), D(max(hi, o, cl)), D(min(lo, o, cl)), D(cl), D(1000))); c = cl
            if j > 20: fl.append(FlowDay(x, D(r.randint(-9000, 9000)), D(r.randint(-9000, 9000))))
            bal = max(1, int(bal * (1 + r.gauss(0, .08)))); cr.append(CreditDay(x, D(bal)))
        H[f"{i:05d}0"] = SymbolHistory("KOSPI" if i % 2 else "KOSDAQ", cs, fl, cr)
    return H, [Candle(x + "T00:00:00", D(0), D(0), D(0), D(repr(v)), D(0)) for x, v in kospi]

def python_run(H, K, stop=0.04):
    s = {**STRAT, "exit": {**STRAT["exit"], "stop_loss": stop}}
    return run_backtest(H, kospi=K, cost=CostModel.from_strategy(s), limits=RiskLimits.from_strategy(s), signal_params=s["signal"],
                        start_nav=D(100_000_000), take_profit=D("0.08"), stop_loss=D(str(stop)), lock_profit=D("0.06"), time_stop=5)

if __name__ == "__main__":
    total = 0
    for seed in range(1, int(sys.argv[3] if len(sys.argv) > 3 else 5) + 1):
        H, K = world(seed)
        with tempfile.TemporaryDirectory() as t:
            t = Path(t); w = lambda f, rows: (t / f).write_text("\n".join(",".join(map(str, x)) for x in rows))
            w("bars.csv", [(s, h.market, c.timestamp[:10], c.open, c.high, c.low, c.close) for s, h in H.items() for c in h.candles])
            w("flow.csv", [(s, f.date, f.foreign_net, f.institution_net) for s, h in H.items() for f in h.flow])
            w("credit.csv", [(s, f.date, f.margin_balance) for s, h in H.items() for f in h.credit])
            w("kospi.csv", [(c.timestamp[:10], c.close) for c in K])
            rust = subprocess.run([sys.argv[2], "parity", "--dir", str(t)], capture_output=True, text=True, check=True).stdout.split()
        p = python_run(H, K); n = lambda x: x.replace("-", "")
        want = [f"{x.symbol},{n(x.entry_date)},{n(x.exit_date)},{int(x.entry_price)},{int(x.exit_price)},{x.quantity},{int(x.pnl * 10000)},{x.reason}" for x in p.trades]
        want.append(f"END,{int(p.end_nav * 10000)}")
        bad = [(a, b) for a, b in zip(want, rust) if a != b]
        assert not bad and len(want) == len(rust), f"seed {seed}: {len(want)} vs {len(rust)} rows, first difference {bad[:1]}"
        total += len(p.trades); print(f"seed {seed}: {len(p.trades)} trades identical, end NAV identical")
    print(f"PARITY OK: {total} trades")
