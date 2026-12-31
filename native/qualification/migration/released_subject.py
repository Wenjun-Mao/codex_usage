"""Run only the pinned historical collector and return observations to Rust.

This is the subject of the interoperability check, not an expected-value
generator. The checkout's application and the previous test suite are absent.
"""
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

if not Path(ledger_schema.__file__).is_relative_to(archive):
    raise RuntimeError('expected the pinned v2.14.0 archive')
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
    return {"outcome": result.outcome}


def attempt(operation):
    try:
        operation()
    except sqlite3.OperationalError as error:
        return str(error)
    return None


def observe():
    receipt, = state.glob("*.schema-7-backup-*/snapshot.json")
    saved = verify_repair_snapshot(receipt)
    result = {"usage_events": saved["usage_events"], "saved_revision": saved["ledger_revision"]}
    with ledger_schema.open_ledger(Path(saved["snapshot"]), read_only=True) as before:
        result["tokens"] = before.execute("select sum(total_tokens) from ledger_usage_events").fetchone()[0]
        result["native_before"] = before.execute(
            "select count(*) from ledger_models where model_key='native-only'").fetchone()[0]
    agent = CodexUsageAgent(settings_file=settings)
    try:
        result["start"] = attempt(agent.start)
    finally:
        agent.stop()
    result["descriptor"] = (state / "agent.json").exists()
    result["capture"] = attempt(lambda: agent_capture.capture_once(home, request_kind="manual", max_workers=1))
    with closing(sqlite3.connect(path)) as parser:
        authorize_cache_connection(parser)
        result["parser"] = attempt(lambda: parser.execute("delete from parser_checkpoints"))
    review = root / step
    snapshot = review / ".codex-usage" / path.name
    snapshot.parent.mkdir(parents=True)
    with ledger_schema.open_ledger(path, read_only=True) as reader:
        result["revision"] = ledger_schema.ledger_revision(reader)
        result["runs"] = reader.execute("select count(*) from capture_runs").fetchone()[0]
        result["native_after"] = reader.execute(
            "select count(*) from ledger_models where model_key='native-only'").fetchone()[0]
        with closing(sqlite3.connect(snapshot)) as copy:
            reader.backup(copy)
    result["reports"] = []
    for _ in range(2):
        report = render_ledger_report(
            review, range_name="all", project_keys=[], theme="auto", timezone_name="UTC",
        )
        result["reports"].append([report.html, bool(report.breakdown_navigation)])
    return result


if step not in {"seed", "adopt", "restart"}:
    raise ValueError("unrecognized operation")
print(json.dumps(seed() if step == "seed" else observe()))
