"""Test-only isolated Python oracle. No application entry point imports this."""
import json
import sqlite3
import sys
from pathlib import Path

repo = Path(__file__).resolve().parents[4]
sys.path[:0] = [str(repo / "src"), str(repo / "tests")]
from codex_usage.ledger_migration import (  # noqa: E402 - import only from the selected reference tree
    LegacyCacheCandidate, migrate_legacy_caches, plan_legacy_migration,
)
from codex_usage.ledger_migration_source import legacy_cache_digest  # noqa: E402 - import only from the selected reference tree
from codex_usage.ledger_schema import open_ledger  # noqa: E402 - import only from the selected reference tree
from codex_usage.ledger_queries import load_ledger_records  # noqa: E402 - import only from the selected reference tree
from codex_usage.session_cache import load_cached_session_data  # noqa: E402 - import only from the selected reference tree
from image_capture_test_support import (  # noqa: E402 - import only from the selected reference tree
    image_call, image_result, session_meta, token_count, turn_context,
)

mode = sys.argv[1]
home, editor, cache, ledger = map(Path, sys.argv[2:])
raw = home / "sessions" / "rollout-task-1.jsonl"
raw.parent.mkdir()
meta = session_meta("task-1")
meta["payload"]["cwd"] = str(home / "checkout")
meta["payload"]["git"] = {"repository_url": "https://example.invalid/demo.git"}
rows = [meta, turn_context(), token_count(100)]
candidates = []
for index, (path, kind) in enumerate([(editor, "VS Code"), (cache, "codex-home")]):
    if index:
        rows.append(token_count(175))
        if mode == "images":
            rows.extend([image_call("call-1", "not retained"), image_result("call-1", count=2)])
    raw.write_text("".join(json.dumps(row) + "\n" for row in rows))
    load_cached_session_data([raw.parent], cache_dir=path.parent,
                             auto_transitions=False, max_workers=1)
    db = sqlite3.connect(path)
    with db:
        db.execute("update schema_meta set value='8' where key='schema_version'")
        db.execute("update schema_meta set value='6' where key='parser_version'")
        if mode != "images":
            db.execute("drop table image_operations")
        if mode == "legacy":
            db.execute("""update parser_checkpoints set state_json=json_remove(state_json,
                '$.history_dependencies','$.history_boundary_digest','$.root_metadata.history_mode')""")
        if mode == "conflict":
            db.execute("update usage_records set model=?", (f"model-{index}",))
        db.execute("""insert into project_transitions values('task-1','demo','Demo',?,?,
            '2026-09-02T10:00:00+00:00',100,'[]','["task-1"]')""", (kind, kind))
    db.close()
    candidates.append(LegacyCacheCandidate(path, legacy_cache_digest(path), kind))

with open_ledger(ledger):
    pass
plan = plan_legacy_migration(ledger, tuple(candidates)).to_dict()
choice = {"task-1": str(cache)} if mode == "conflict" else {}
if mode == "conflict":
    try:
        migrate_legacy_caches(ledger, tuple(candidates))
    except ValueError as error:
        assert "precedence" in str(error)
    else:
        raise AssertionError("expected precedence error")
if mode == "repair":
    before = raw.read_bytes()
    raw.write_bytes(b"x" * len(before))
    try:
        migrate_legacy_caches(ledger, tuple(candidates))
    except RuntimeError as error:
        assert "checkpoint" in str(error)
    else:
        raise AssertionError("expected failed normalization")
    raw.write_bytes(before)
    interrupted = home / ".codex-usage" / "usage-ledger.sqlite3"
    with open_ledger(ledger) as src, open_ledger(interrupted) as target:
        src.backup(target)
result = migrate_legacy_caches(ledger, tuple(candidates), precedence=choice)
repeated = None if choice else migrate_legacy_caches(ledger, tuple(candidates))
totals = [r.usage.total_tokens for r in load_ledger_records(ledger)]
print(json.dumps(dict(plan=plan, result=result, repeated=repeated, totals=totals)))
