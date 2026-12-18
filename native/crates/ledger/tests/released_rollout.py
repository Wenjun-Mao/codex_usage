"""Offline v2.14.0 oracle. Called only by released_rollout.rs."""
import json
import sqlite3
import sys
from contextlib import closing
from pathlib import Path
from unittest.mock import patch

step, workspace = sys.argv[1:]
root = Path(workspace).resolve(strict=True)
archive = root / "release.zip"
sys.path.insert(0, str(archive / "src"))

from codex_usage import agent_capture, ledger_schema  # noqa: E402
from codex_usage.agent_reports import render_ledger_report  # noqa: E402
from codex_usage.agent_runtime import CodexUsageAgent  # noqa: E402
from codex_usage.ledger_repair_snapshot import verify_repair_snapshot  # noqa: E402
from codex_usage.ledger_writer_contract import authorize_cache_connection  # noqa: E402

assert Path(ledger_schema.__file__).is_relative_to(archive)
home = root / "home"
state = home / ".codex-usage"
path = state / "usage-ledger.sqlite3"
settings = root / "config" / "settings.json"


def seed():
    (home / "sessions").mkdir(parents=True)
    settings.parent.mkdir()
    settings.write_text(json.dumps({"schema_version": 1, "codex_home": str(home)}), encoding="utf-8")
    key = "00000000-0000-4000-8000-000000000001"
    stamp = "2026-01-01T12:00:00Z"
    counts = {"input_tokens": 1000, "output_tokens": 234, "total_tokens": 1234}
    payloads = [
        ("session_meta", {"id": key, "cwd": str(root), "timestamp": stamp}),
        ("turn_context", {"turn_id": "turn", "model": "gpt-5"}),
        ("event_msg", {"type": "token_count", "info": {
            "total_token_usage": counts, "last_token_usage": counts,
        }}),
    ]
    rollout = home / "sessions" / f"rollout-2026-01-01T12-00-00-{key}.jsonl"
    with rollout.open("x", encoding="utf-8") as stream:
        for kind, payload in payloads:
            print(json.dumps(dict(timestamp=stamp, type=kind, payload=payload)), file=stream)
    # The fixture has no live account or probe. Keep the actual parser,
    # collector, SQLite, read and report implementations unmodified.
    with patch.object(agent_capture, "capture_quota_read", return_value=None):
        result = agent_capture.capture_once(home, request_kind="manual", max_workers=1)
    assert result.outcome == "success", result.error


def refused(operation):
    try:
        operation()
    except sqlite3.OperationalError as error:
        assert "no such function: codex_usage_native_v3" in str(error), str(error)
    else:
        raise AssertionError("v2.14.0 unexpectedly obtained capture authority")


def check():
    receipt, = state.glob("*.schema-7-backup-*/snapshot.json")
    saved = verify_repair_snapshot(receipt)
    assert saved["usage_events"] == 1
    with ledger_schema.open_ledger(Path(saved["snapshot"]), read_only=True) as before:
        assert before.execute("select sum(total_tokens) from ledger_usage_events").fetchone()[0] == 1234
        assert before.execute("select count(*) from ledger_models where model_key='native-only'").fetchone()[0] == 0
    agent = CodexUsageAgent(settings_file=settings)
    try:
        refused(agent.start)
    finally:
        agent.stop()
    assert not (state / "agent.json").exists()
    refused(lambda: agent_capture.capture_once(home, request_kind="manual", max_workers=1))
    with closing(sqlite3.connect(path)) as parser:
        authorize_cache_connection(parser)
        refused(lambda: parser.execute("delete from parser_checkpoints"))
    review = root / step
    snapshot = review / ".codex-usage" / path.name
    snapshot.parent.mkdir(parents=True)
    with ledger_schema.open_ledger(path, read_only=True) as reader:
        assert ledger_schema.ledger_revision(reader) == saved["ledger_revision"] + 1
        assert reader.execute("select count(*) from capture_runs").fetchone()[0] == 1
        assert reader.execute("select count(*) from ledger_models where model_key='native-only'").fetchone()[0] == 1
        with closing(sqlite3.connect(snapshot)) as copy:
            reader.backup(copy)
    for _ in range(2):
        report = render_ledger_report(
            review, range_name="all", project_keys=[], theme="auto", timezone_name="UTC",
        )
        assert "1,234" in report.html and report.breakdown_navigation
    with ledger_schema.open_ledger(snapshot, read_only=True) as db:
        assert db.execute("select count(*) from rendered_reports").fetchone()[0] > 0


if step == "seed":
    seed()
else:
    assert step in ("adopt", "restart")
    check()
