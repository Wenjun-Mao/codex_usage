"""A rebound parent must not strand a dependent append ahead of the ledger."""
import json

import pytest

from codex_usage import agent_capture
from codex_usage.agent_paths import ledger_database_path
from codex_usage.agent_rebuild import rebuild_stale_source_slice
from codex_usage.agent_rebuild_models import RebuildOutcome
from codex_usage.ledger_queries import load_ledger_records
from codex_usage.ledger_schema import open_ledger
from codex_usage.session_history import PAGE_KEY_PREFIX
from test_continuation_rebind import capture
from test_paginated_history import PAGE, THREAD, meta, rollout_name, tokens, write_rows
from test_paginated_lineage import NEXT, reference


def _deltas(ledger, path):
    return [r.usage.total_tokens for r in load_ledger_records(ledger) if r.file_path == path]


def _boundary(ledger, key):
    with open_ledger(ledger, read_only=True) as db:
        row = db.execute("""select p.byte_offset, p.next_record_index,
            g.captured_size, g.record_count, s.stale_reason
            from ledger_sources s join ledger_generations g using(source_id)
            join parser_checkpoints p on p.file_key=s.source_key
            where s.source_key=? and g.status='trusted'""", (key,)).fetchone()
    return tuple(row)


@pytest.mark.parametrize("parent_id, child_id", [(PAGE, NEXT), (NEXT, PAGE)],
                         ids=["parent-sorts-first", "child-sorts-first"])
def test_parent_rebind_does_not_strand_dependent_append(tmp_path, monkeypatch, parent_id, child_id):
    monkeypatch.setattr(agent_capture, "capture_quota_read", lambda *_: None)
    sessions = tmp_path / "sessions"
    ledger = ledger_database_path(tmp_path)
    ancestor = write_rows(sessions / rollout_name(), [meta(history_mode="paginated"), tokens(100, ordinal=1)])
    parent = write_rows(sessions / rollout_name(physical=parent_id), [
        meta(stamp="2026-10-13T02:00:00Z", base=reference(THREAD, ancestor, 2)),
        {"type": "turn_context", "ordinal": 3, "payload": {"model": "gpt-6.1-sol", "turn_id": "parent"}},
        tokens(120, "2026-10-13T02:01:00Z", ordinal=4),
        tokens(150, "2026-10-13T02:02:00Z", ordinal=5),
    ])
    child = write_rows(sessions / rollout_name(physical=child_id), [
        meta(stamp="2026-10-13T03:00:00Z", base=reference(parent_id, parent, 6)),
        tokens(175, "2026-10-13T03:01:00Z", ordinal=7),
    ])
    child_key = PAGE_KEY_PREFIX + child_id
    first = capture(tmp_path)
    assert first.status.coverage.complete
    assert _deltas(ledger, ancestor) == [100]
    assert _deltas(ledger, parent) == [20, 30]
    assert _deltas(ledger, child) == [25]
    before = _boundary(ledger, child_key)
    assert before[:4] == (child.stat().st_size, 1, child.stat().st_size, 1)

    ancestor.unlink()
    capture(tmp_path)
    assert _boundary(ledger, child_key) == before
    assert _deltas(ledger, ancestor) == [100]

    replacement = parent.with_suffix(".replacement")
    replacement.write_bytes(parent.read_bytes() + (
        json.dumps(tokens(175, "2026-10-13T04:00:00Z", ordinal=6)) + "\n").encode())
    old_inode = parent.stat().st_ino
    replacement.replace(parent)
    assert parent.stat().st_ino != old_inode
    with child.open("a") as stream:
        stream.write(json.dumps(tokens(210, "2026-10-13T05:00:00Z", ordinal=8)) + "\n")

    # The two remaining files are both dirty and fit in one capture group.
    rebound = capture(tmp_path)
    assert _deltas(ledger, parent) == [20, 30, 25]
    assert _deltas(ledger, ancestor) == [100]
    after = _boundary(ledger, child_key)
    child_deltas = _deltas(ledger, child)
    capture(tmp_path)
    assert _boundary(ledger, child_key) == after
    assert _deltas(ledger, child) == child_deltas

    assert child_deltas == [25]
    assert after[:4] == before[:4]
    assert not rebound.status.coverage.complete
    assert rebound.status.coverage.pending_bytes == child.stat().st_size - before[0]
    assert rebound.stats.files_appended == 1
    staged = rebuild_stale_source_slice(tmp_path, child_key, max_bytes=1024 * 1024)
    assert staged.outcome == RebuildOutcome.BLOCKED
    assert _deltas(ledger, child) == [25]

    # Once the complete source chain is available the staged rebuild can
    # authoritatively incorporate the waiting suffix, exactly once.
    write_rows(ancestor, [meta(history_mode="paginated"), tokens(100, ordinal=1)])
    assert rebuild_stale_source_slice(tmp_path, child_key, max_bytes=1024 * 1024).complete
    assert _deltas(ledger, child) == [25, 35]
    assert _boundary(ledger, child_key)[:4] == (child.stat().st_size, 2, child.stat().st_size, 2)
