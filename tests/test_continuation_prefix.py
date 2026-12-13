"""A bad later row must neither discard a valid prefix nor advance accounting past a gap."""
import json

import pytest

from codex_usage import agent_capture
from codex_usage.agent_paths import ledger_database_path
from codex_usage.agent_rebuild import rebuild_stale_source_slice, stale_source_keys
from codex_usage.ledger_schema import open_ledger
from codex_usage.session_row_relevance import CHECKPOINT_DIGEST_BYTES
from test_continuation_rebind import ASTRA, KEY, capture, events, prepare, replace_with_tail, tokens
from test_paginated_history import corpus


@pytest.fixture(autouse=True)
def offline(monkeypatch):
    monkeypatch.setattr(agent_capture, "capture_quota_read", lambda *_: None)


def _row(value):
    return json.dumps(value).encode() + b"\n"


@pytest.mark.parametrize("padding,changed", [
    (0, False), (CHECKPOINT_DIGEST_BYTES // 2, False),
    (0, True), (CHECKPOINT_DIGEST_BYTES, True),
], ids=["original", "overlapping-windows", "wrong-model", "unverified-middle"])
def test_returning_checkpoint_inode_requires_an_exact_repair(tmp_path, padding, changed):
    legacy, page, _ = corpus(tmp_path / "sessions", 120)
    lines = page.read_bytes().splitlines()
    lines[1] = b" " * padding + lines[1] + b" " * padding
    original = b"\n".join(lines) + b"\n"
    page.write_bytes(original)
    inode = page.stat().st_ino
    capture(tmp_path)
    trusted = events(tmp_path)
    assert [r[-1] for r in trusted] == [100, 20, 30]
    legacy.unlink()

    # Keep the original object so restoration exercises inode reuse on every filesystem.
    held = tmp_path / "original"
    page.replace(held)
    page.write_bytes(original.replace(b'"total_tokens": 150', b'"total_tokens": 180'))
    assert capture(tmp_path).status.coverage.stale_sources == 1
    if changed:
        held.write_bytes(original.replace(b"gpt-6.1-sol", b"gpt-6.2-sol"))
        assert held.read_bytes() != original
    held.replace(page)
    assert page.stat().st_ino == inode
    assert capture(tmp_path).status.coverage.stale_sources == int(changed)
    assert events(tmp_path) == trusted
    again = capture(tmp_path)
    assert again.status.coverage.stale_sources == int(changed)
    if not changed:
        assert again.stats.source_bytes_read == 0
    assert events(tmp_path) == trusted


@pytest.mark.parametrize("bad", [
    _row(tokens(180, ordinal=10)), _row(tokens(260, ordinal=9)), _row(tokens(270, ordinal=None)),
    _row(tokens(270, stamp="bad", ordinal=10)), _row({"ordinal": 10, "type": "session_meta"}),
    b"not json\n", b"\xff\n",
    _row(tokens(270, stamp=10**20, ordinal=10)), _row(tokens(270, stamp=True, ordinal=10)),
    _row(tokens(270, stamp="0001-01-01T00:00:00+12:00", ordinal=10)),
    b'{"type":"event_msg","ordinal":' + b"9" * 6000 + b'}\n',
], ids=["decreasing", "duplicate-conflict", "no-ordinal", "bad-time", "second-header", "invalid-json",
        "invalid-bytes", "time-overflow", "time-bool", "time-zone-underflow", "integer-overflow"])
def test_publish_only_valid_prefix_then_resume_after_repair(tmp_path, bad):
    page, _, _ = prepare(tmp_path)
    replace_with_tail(page)
    good_end = page.stat().st_size
    valid = _row(tokens(250, stamp="2026-10-13T04:00:00Z", ordinal=10))
    later = _row(tokens(260, stamp="2026-10-13T05:00:00Z", ordinal=11))
    with page.open("ab") as stream:
        stream.write(bad + later)
    result = capture(tmp_path)
    assert [e[-1] for e in events(tmp_path)] == [100, 20, 30, 25, 65]
    assert result.status.coverage.pending_bytes == len(bad + later)
    assert not result.status.coverage.complete
    assert capture(tmp_path).status.coverage.stale_sources == 1
    with open_ledger(ledger_database_path(tmp_path), read_only=True) as db:
        offset, state = db.execute("select byte_offset, state_json from parser_checkpoints where file_key=?",
                                   (KEY,)).fetchone()
    assert offset == good_end
    assert json.loads(state)["rebound_ordinal"] == 9
    with page.open("r+b") as stream:
        stream.seek(good_end)
        stream.write(valid + later)
        stream.truncate()
    assert capture(tmp_path).status.coverage.complete
    assert capture(tmp_path).stats.files_appended == 0
    assert [e[-1] for e in events(tmp_path)] == [100, 20, 30, 25, 65, 10, 10]
    assert all(e[1:3] == (ASTRA, "new") for e in events(tmp_path)[-2:])


def test_conflict_before_any_usage_can_be_retried_after_replacement(tmp_path):
    page, _, _ = prepare(tmp_path)
    saved = page.read_bytes()
    replace_with_tail(page, change=lambda prefix: prefix + _row(tokens(180, ordinal=4)))
    first = capture(tmp_path)
    assert first.status.coverage.stale_sources
    assert [e[-1] for e in events(tmp_path)] == [100, 20, 30]
    assert capture(tmp_path).stats.files_appended == 0
    replace_with_tail(page, change=lambda _: saved)
    assert capture(tmp_path).status.coverage.complete
    assert [e[-1] for e in events(tmp_path)] == [100, 20, 30, 25, 65]


@pytest.mark.parametrize("size", [1, 1024 * 1024])
def test_replay_stays_excluded_through_exact_opening_restoration(tmp_path, size):
    page, legacy, original = prepare(tmp_path, gap=True)
    copied = b"".join(page.read_bytes().splitlines(keepends=True)[-2:])
    replace_with_tail(page, change=lambda old: old + copied)
    assert capture(tmp_path).status.coverage.history_gap_sources == 1
    assert [r[-1] for r in events(tmp_path)] == [30, 25, 65]
    legacy.write_bytes(original)
    capture(tmp_path)
    assert KEY in stale_source_keys(ledger_database_path(tmp_path))
    for _ in range(15):
        update = rebuild_stale_source_slice(tmp_path, KEY, max_bytes=size)
        if update.complete:
            break
    assert update.complete
    assert capture(tmp_path).status.coverage.complete
    assert [e[-1] for e in events(tmp_path)] == [100, 20, 30, 25, 65]
    with page.open("ab") as stream:
        stream.write(copied)
        stream.write(_row(tokens(250, stamp="2026-10-13T04:00:00Z", ordinal=10)))
    assert capture(tmp_path).status.coverage.complete
    assert [e[-1] for e in events(tmp_path)] == [100, 20, 30, 25, 65, 10]


def test_fragmented_newline_stays_pending_until_counter_is_complete(tmp_path):
    page, _, _ = prepare(tmp_path)
    replace_with_tail(page)
    with page.open("ab") as stream:
        body = _row(tokens(250, stamp="2026-10-13T04:00:00Z", ordinal=10))[:-1]
        stream.write(body)
    assert capture(tmp_path).status.coverage.pending_bytes == len(body)
    assert capture(tmp_path).status.coverage.pending_bytes == len(body)
    assert [e[-1] for e in events(tmp_path)] == [100, 20, 30, 25, 65]
    with page.open("ab") as stream:
        stream.write(b"\n" + _row(tokens(260, stamp="2026-10-13T05:00:00Z", ordinal=11)))
    assert capture(tmp_path).status.coverage.complete
    assert [e[-1] for e in events(tmp_path)] == [100, 20, 30, 25, 65, 10, 10]


@pytest.mark.parametrize("damage", [False, True])
def test_previously_verified_intervening_model_and_turn_are_respected(tmp_path, damage):
    page, _, _ = prepare(tmp_path)
    with page.open("ab") as stream:
        stream.write(_row({"type": "turn_context", "ordinal": 6,
                           "payload": {"model": ASTRA, "turn_id": "new"}}))
        stream.write(_row({"type": "event_msg", "ordinal": 7,
                           "payload": {"type": "task_started", "turn_id": "active"}}))
    capture(tmp_path)
    if damage:
        with open_ledger(ledger_database_path(tmp_path)) as db:
            db.execute("""update parser_checkpoints set state_json=json_set(
               state_json, '$.current_model','gpt-6.1-sol') where file_key=?""", (KEY,))
            db.commit()
    other = page.with_suffix(".new")
    other.write_bytes(page.read_bytes() + _row(tokens(200, stamp="2026-10-13T03:00:00Z", ordinal=8)))
    other.replace(page)
    result = capture(tmp_path)
    assert result.status.coverage.complete == (not damage)
    if damage:
        assert [e[-1] for e in events(tmp_path)] == [100, 20, 30]
    else:
        assert events(tmp_path)[-1][1:] == (ASTRA, "active", 50)
