from __future__ import annotations

from datetime import date, datetime
from decimal import Decimal
from pathlib import Path
from zoneinfo import ZoneInfo

from krx_toss.agents.handoff import enqueue_qa, enqueue_research, is_pending, path_is_forbidden, read_json
from krx_toss.agents.orchestrator import _prompt_up_to_date
from krx_toss.agents.pnl_brief import build_pnl_brief, brief_markdown, should_run_pnl_today, write_pnl_brief
from krx_toss.agents.alerts_text import agent_commenced, agent_completed, tick_summary
from krx_toss.agents.runner import AgentRunResult, auto_backends
from krx_toss.config import load_settings
from krx_toss.execution.blotter import Blotter

KST = ZoneInfo("Asia/Seoul")


def test_path_is_forbidden() -> None:
    assert path_is_forbidden("config/creds.csv")
    assert path_is_forbidden(Path("config/nasang_bot_token"))
    assert not path_is_forbidden("config/strategy.yaml")


def test_pnl_brief_and_research_queue(tmp_path: Path) -> None:
    root = tmp_path
    (root / "config").mkdir()
    (root / "config" / "settings.yaml").write_text(
        "\n".join(
            [
                "base_url: https://example.invalid",
                "dry_run: true",
                "timezone: Asia/Seoul",
                "paths:",
                "  cache_dir: data/cache",
                "  blotter_db: data/blotter.sqlite",
                "  kill_switch: data/kill_switch.json",
                "  logs_dir: logs",
                "  signals_path: data/cache/signals.json",
            ]
        ),
        encoding="utf-8",
    )
    (root / "config" / "strategy.yaml").write_text("signal: {}\nentry: {}\nexit: {}\nrisk: {}\n", encoding="utf-8")
    settings = load_settings(root)
    blotter = Blotter(settings.blotter_db)
    blotter.add_realized(date(2026, 9, 4), Decimal("-120000"))
    blotter.close()

    now = datetime(2026, 9, 4, 15, 45, tzinfo=KST)
    assert should_run_pnl_today(settings, session_date=now.date())
    brief = build_pnl_brief(settings, marks={}, now=now)
    assert brief["session_date"] == "2026-09-04"
    assert brief["realized_today_krw"] == "-120000"
    path = write_pnl_brief(settings, brief)
    assert path.exists()
    assert (settings.root / "data" / "agents" / "pnl_brief.md").exists()
    assert "Realized today" in brief_markdown(brief)
    assert is_pending(settings.root / "data" / "agents" / "queue" / "research_request.json")
    assert not should_run_pnl_today(settings, session_date=now.date())


def test_prompt_up_to_date_skips_rewrite(tmp_path: Path) -> None:
    enqueue_research(tmp_path, reason="test", brief_path="data/agents/pnl_brief.json")
    prompts = tmp_path / "data" / "agents" / "prompts"
    prompts.mkdir(parents=True)
    prompt = prompts / "strategy-researcher.txt"
    prompt.write_text("ready\n", encoding="utf-8")
    assert _prompt_up_to_date(tmp_path, "strategy-researcher")


def test_enqueue_qa(tmp_path: Path) -> None:
    path = enqueue_qa(tmp_path, summary="candidate", files=["config/strategy.yaml"], candidate_id="alpha-1")
    data = read_json(path)
    assert data is not None
    assert data["status"] == "pending"
    assert data["candidate_id"] == "alpha-1"
    research = enqueue_research(tmp_path, reason="test", brief_path="data/agents/pnl_brief.json")
    assert is_pending(research)


def test_auto_backends_skips_sdk_on_windows(monkeypatch) -> None:
    monkeypatch.setattr("krx_toss.agents.runner.sys.platform", "win32")
    monkeypatch.setattr("krx_toss.agents.runner._SDK_BROKEN_ON_WINDOWS", True)
    assert auto_backends() == ["cli", "file"]


def test_auto_backends_uses_sdk_elsewhere(monkeypatch) -> None:
    monkeypatch.setattr("krx_toss.agents.runner.sys.platform", "linux")
    monkeypatch.setattr("krx_toss.agents.runner._SDK_BROKEN_ON_WINDOWS", False)
    assert auto_backends() == ["sdk", "cli", "file"]


def test_agent_alert_text() -> None:
    commenced = agent_commenced("strategy-researcher", backend="cli")
    assert "started" in commenced
    assert "strategy-researcher" in commenced
    done = agent_completed(
        "qa",
        AgentRunResult("qa", "finished", "ok", "cli"),
        git={"status": "pushed", "commit": "abc1234", "detail": "2 file(s)"},
    )
    assert "finished" in done
    assert "abc1234" in done
    assert tick_summary({"qa": "finished"}) != ""
    assert tick_summary({"idle": "ok"}) == ""
