"""A moved storage object cannot turn verified continuation usage into zero."""
import json
from pathlib import Path

import pytest

from codex_usage import agent_capture
from codex_usage import session_cache_refresh
from codex_usage.agent_paths import ledger_database_path
from codex_usage.agent_rebuild import rebuild_stale_source_slice, stale_source_keys
from codex_usage.ledger_queries import load_ledger_records, load_ledger_status
from codex_usage.ledger_schema import open_ledger
from codex_usage.session_history import PAGE_KEY_PREFIX
from codex_usage.session_history_invalidation import mark_history_invalidations
from test_paginated_history import PAGE, THREAD, corpus, tokens

KEY = PAGE_KEY_PREFIX + PAGE
ASTRA = "gpt-6.3-astra"


def capture(home):
    result = agent_capture.capture_once(home, request_kind="scheduled", max_workers=1,
                                        auto_transitions=False)
    assert result.outcome == "success", result.error
    return result


def replace_with_tail(page, *, change=lambda prefix: prefix):
    old = page.stat()
    other = page.with_suffix(".new")
    other.write_bytes(change(page.read_bytes()))
    with other.open("a") as stream:
        for row in [
            {"type": "turn_context", "ordinal": 6, "payload": {"model": ASTRA, "turn_id": "new"}},
            tokens(175, "2026-10-13T03:00:00Z", ordinal=7),
            tokens(175, "2026-10-13T03:00:01Z", ordinal=8),
            tokens(240, "2026-10-13T03:00:02Z", ordinal=9),
        ]:
            stream.write(json.dumps(row) + "\n")
    other.replace(page)
    assert page.stat().st_ino != old.st_ino


def prepare(home, *, gap=False):
    legacy, page, _ = corpus(home / "sessions", 120)
    original = legacy.read_bytes()
    if gap:
        legacy.unlink()
    capture(home)
    if not gap:
        legacy.unlink()
    return page, legacy, original


def events(home):
    return sorted((r.timestamp.isoformat(), r.model, r.turn_id, r.usage.total_tokens)
                  for r in load_ledger_records(ledger_database_path(home)))


@pytest.fixture(autouse=True)
def offline(monkeypatch):
    monkeypatch.setattr(agent_capture, "capture_quota_read", lambda *_: None)


def test_absent_predecessor_replacement_retains_old_usage_and_counts_later_model_once(tmp_path):
    page, _, _ = prepare(tmp_path)
    old = events(tmp_path)
    assert [e[-1] for e in old] == [100, 20, 30]
    replace_with_tail(page)
    result = capture(tmp_path)
    expected = old + [
        ("2026-10-13T03:00:00+00:00", ASTRA, "new", 25),
        ("2026-10-13T03:00:02+00:00", ASTRA, "new", 65),
    ]
    assert events(tmp_path) == expected
    assert result.stats.files_appended == 1 and not result.stats.files_full_parsed
    assert not result.status.coverage.stale_sources
    assert capture(tmp_path).stats.source_bytes_read == 0
    assert events(tmp_path) == expected
    with open_ledger(ledger_database_path(tmp_path), read_only=True) as db:
        assert [tuple(row) for row in db.execute("""select status,record_count
            from ledger_generations join ledger_sources using(source_id)
            where source_key=? order by generation_number""", (KEY,))] == [
                ("superseded", 2), ("trusted", 4)]


@pytest.mark.parametrize("recorded", [False, True])
@pytest.mark.parametrize("denied", ["checkout", "git"])
def test_denied_checkout_cannot_hide_recovered_usage(tmp_path, monkeypatch, recorded, denied):
    legacy, page, _ = corpus(tmp_path / "sessions", 120)
    checkout = tmp_path / "offline"
    checkout.mkdir()
    header, remainder = page.read_bytes().split(b"\n", 1)
    meta = json.loads(header)
    meta["payload"]["cwd"] = str(checkout)
    if recorded:
        meta["payload"]["git"] = {"repository_url": "https://example.org/org/recorded.git"}
    page.write_bytes(json.dumps(meta).encode() + b"\n" + remainder)
    capture(tmp_path)
    legacy.unlink()
    replace_with_tail(page)
    blocked = checkout if denied == "checkout" else checkout / ".git"
    # Python 3.14 no longer implements these predicates through Path.stat.
    predicate = "exists" if denied == "checkout" else "is_dir"
    check = getattr(Path, predicate)
    probes = []

    def guarded(path, *args, **kwargs):
        if path == blocked:
            probes.append(path)
            raise PermissionError("checkout unavailable")
        return check(path, *args, **kwargs)

    monkeypatch.setattr(Path, predicate, guarded)
    assert capture(tmp_path).status.coverage.complete
    assert probes
    records = load_ledger_records(ledger_database_path(tmp_path))
    recovered = [r for r in records if r.model == ASTRA]
    assert sum(r.usage.total_tokens for r in recovered) == 90
    assert {r.project_label for r in recovered} == {"recorded" if recorded else "offline"}
    assert capture(tmp_path).stats.files_appended == 0


def test_already_stuck_unchanged_page_recovers_in_slices(tmp_path, monkeypatch):
    page, _, _ = prepare(tmp_path)
    replace_with_tail(page)
    with open_ledger(ledger_database_path(tmp_path)) as db:
        stat = page.stat()
        error = "stale append checkpoint: source no longer satisfies the guarded append-only contract"
        db.execute("update files set size_bytes=?,mtime_ns=?,error=? where file_key=?",
                   (stat.st_size, stat.st_mtime_ns, error, KEY))
        db.execute("""update ledger_sources set is_stale=1,stale_reason=?,error=?,size_bytes=?,
                   mtime_ns=? where source_key=?""", (error, error, stat.st_size, stat.st_mtime_ns, KEY))
        db.commit()
    monkeypatch.setattr(agent_capture, "CAPTURE_FILE_QUANTUM_BYTES", 1)
    for _ in range(4):
        capture(tmp_path)
    assert [e[-1] for e in events(tmp_path)] == [100, 20, 30, 25, 65]
    assert not load_ledger_status(ledger_database_path(tmp_path)).coverage.pending_files


@pytest.mark.parametrize("change", [
    lambda b: b.replace(b'"/repo"', b'"/evil"'),
    lambda b: b.replace(b'"total_tokens": 150', b'"total_tokens": 180'),
    lambda b: b.splitlines(keepends=True)[0],
])
def test_unproved_replacement_never_overwrites_trusted_facts(tmp_path, change):
    page, _, _ = prepare(tmp_path)
    old = events(tmp_path)
    replace_with_tail(page, change=change)
    for _ in range(2):
        result = capture(tmp_path)
        assert result.status.coverage.stale_sources
        assert events(tmp_path) == old


def test_partial_opening_remains_partial_until_exact_restoration(tmp_path):
    page, legacy, original = prepare(tmp_path, gap=True)
    replace_with_tail(page)
    result = capture(tmp_path)
    assert result.status.coverage.history_gap_sources == 1
    assert [r[-1] for r in events(tmp_path)] == [30, 25, 65]
    ledger = ledger_database_path(tmp_path)
    assert KEY not in stale_source_keys(ledger)
    legacy.write_bytes(original)
    capture(tmp_path)
    assert KEY in stale_source_keys(ledger)
    assert rebuild_stale_source_slice(tmp_path, KEY, max_bytes=1024 * 1024).complete
    assert capture(tmp_path).status.coverage.history_gap_sources == 0
    assert [r[-1] for r in events(tmp_path)] == [100, 20, 30, 25, 65]


@pytest.mark.parametrize("damage", ["checkpoint", "lineage", "legacy", "invalidation",
                                    "short_base", "trusted", "missing_fact", "model"])
def test_conflict_does_not_become_an_append(tmp_path, damage):
    page, legacy, original = prepare(tmp_path)
    replace_with_tail(page)
    with open_ledger(ledger_database_path(tmp_path)) as db:
        db.execute("begin immediate")
        if damage == "short_base":
            legacy.write_bytes(original[:-1])
        elif damage == "invalidation":
            mark_history_invalidations(db, [KEY])
        elif damage == "trusted":
            db.execute("""update ledger_generations set boundary_sha256='different' where
                       source_id=(select source_id from ledger_sources where source_key=?)""", (KEY,))
        elif damage == "missing_fact":
            db.execute("delete from usage_records where file_key=? and record_index=0", (KEY,))
        elif damage == "model":
            db.execute("update usage_records set model='wrong' where file_key=?", (KEY,))
        else:
            state = json.loads(db.execute(
                "select state_json from parser_checkpoints where file_key=?", (KEY,)).fetchone()[0])
            if damage == "legacy":
                del state["history_dependencies"]
            elif damage == "lineage":
                state["root_metadata"]["history_base"]["end_byte_offset"] += 1
            else:
                state["previous_usage"]["total_tokens"] -= 1
                state["previous_usage"]["input_tokens"] -= 1
            db.execute("update parser_checkpoints set state_json=? where file_key=?", (json.dumps(state), KEY))
        db.commit()
    old = events(tmp_path)
    result = capture(tmp_path)
    assert result.status.coverage.stale_sources
    assert events(tmp_path) == old


@pytest.mark.parametrize("race", ["file", "generation", "invalidation", "checkpoint"])
def test_rebind_is_provisional_until_commit(tmp_path, monkeypatch, race):
    page, _, _ = prepare(tmp_path)
    old = events(tmp_path)
    replace_with_tail(page)
    check = session_cache_refresh.check_rebind

    def interfere(db, entry, expected, plan):
        if race == "file":
            other = page.with_suffix(".replacement")
            other.write_bytes(page.read_bytes())
            other.replace(page)
        elif race == "generation":
            db.execute("update ledger_generations set status='superseded'")
        elif race == "invalidation":
            mark_history_invalidations(db, [KEY])
        else:
            db.execute("update parser_checkpoints set next_record_index=0 where file_key=?", (KEY,))
        return check(db, entry, expected, plan)

    monkeypatch.setattr(session_cache_refresh, "check_rebind", interfere)
    result = agent_capture.capture_once(tmp_path, request_kind="manual", max_workers=1, auto_transitions=False)
    if race == "file":
        # The built-in retry still has the old inventory. It can only record
        # the stale source, not adopt the newer identity within this request.
        assert result.outcome == "success" and result.status.coverage.stale_sources
        assert result.stats.files_appended == 0
    else:
        assert result.outcome == "failed" and "StaleAppendCheckpointError" in result.error
    assert events(tmp_path) == old
    monkeypatch.setattr(session_cache_refresh, "check_rebind", check)
    capture(tmp_path)
    assert [e[-1] for e in events(tmp_path)] == [100, 20, 30, 25, 65]


@pytest.mark.parametrize("gap", [False, True])
def test_replayed_counters_and_old_model_split_across_restarts_do_not_recharge(tmp_path, monkeypatch, gap):
    page, _, _ = prepare(tmp_path, gap=gap)
    old = events(tmp_path)
    prefix = page.read_bytes()
    # Replay 120 and 150 from the retained interval. A simple positive-delta
    # comparison would lower the baseline to 120 and charge another 30.
    again = b"".join(prefix.splitlines(keepends=True)[-2:])
    replace_with_tail(page, change=lambda data: data + again)
    monkeypatch.setattr(agent_capture, "CAPTURE_FILE_QUANTUM_BYTES", 1)
    for _ in range(2):
        capture(tmp_path)
        assert events(tmp_path) == old
    for _ in range(4):
        capture(tmp_path)
    assert events(tmp_path) == old + [
        ("2026-10-13T03:00:00+00:00", ASTRA, "new", 25),
        ("2026-10-13T03:00:02+00:00", ASTRA, "new", 65),
    ]
    with page.open("ab") as stream:
        stream.write(prefix.splitlines(keepends=True)[1])
        stream.write(json.dumps(tokens(255, "2026-10-13T04:00:00Z", ordinal=10)).encode() + b"\n")
    capture(tmp_path)
    capture(tmp_path)
    assert events(tmp_path)[-1][1:] == (ASTRA, "new", 15)
    assert capture(tmp_path).status.coverage.history_gap_sources == int(gap)


def test_missing_checkpoint_never_replaces_a_trusted_longer_page(tmp_path):
    page, legacy, original = prepare(tmp_path)
    old = events(tmp_path)
    legacy.write_bytes(original)
    with open_ledger(ledger_database_path(tmp_path)) as db:
        db.execute("delete from parser_checkpoints where file_key=?", (KEY,))
        db.commit()
    other = page.with_suffix(".replacement")
    other.write_bytes(b"".join(page.read_bytes().splitlines(keepends=True)[:-1]))
    other.replace(page)
    for _ in range(2):
        result = capture(tmp_path)
        assert events(tmp_path) == old
        assert result.status.coverage.stale_sources


@pytest.mark.parametrize("damage", ["gap", "digest", "model", "turn", "schema"])
def test_damaged_saved_evidence_is_not_authority_to_resume(tmp_path, damage):
    page, _, _ = prepare(tmp_path, gap=damage == "gap")
    old = events(tmp_path)
    replace_with_tail(page)
    with open_ledger(ledger_database_path(tmp_path)) as db:
        state = json.loads(db.execute(
            "select state_json from parser_checkpoints where file_key=?", (KEY,)).fetchone()[0])
        if damage == "gap":
            del state["history_gap_ordinal"]
            state["history_boundary_digest"] = "d" * 64
        elif damage == "digest":
            state["history_boundary_digest"] = "bogus"
        elif damage == "model":
            state["current_model"] = ASTRA
        elif damage == "turn":
            state["current_turn_id"] = "invented-turn"
        else:
            state["previous_usage"]["cache_write_input_tokens"] = False
        db.execute("update parser_checkpoints set state_json=? where file_key=?", (json.dumps(state), KEY))
        db.commit()
    result = capture(tmp_path)
    assert result.status.coverage.stale_sources
    assert events(tmp_path) == old


def test_second_replacement_before_outer_normalization_does_not_strand_suffix(tmp_path, monkeypatch):
    page, _, _ = prepare(tmp_path)
    replace_with_tail(page)
    normalize = agent_capture.synchronize_parser_workset
    swapped = False

    def swap(path, **kwargs):
        nonlocal swapped
        if not swapped:
            swapped = True
            other = page.with_suffix(".another")
            other.write_bytes(page.read_bytes() + json.dumps(
                tokens(250, "2026-10-13T04:00:00Z", ordinal=10)).encode() + b"\n")
            other.replace(page)
        return normalize(path, **kwargs)

    monkeypatch.setattr(agent_capture, "synchronize_parser_workset", swap)
    agent_capture.capture_once(tmp_path, request_kind="manual", max_workers=1, auto_transitions=False)
    assert swapped
    capture(tmp_path)
    assert [e[-1] for e in events(tmp_path)] == [100, 20, 30, 25, 65, 10]
    assert not capture(tmp_path).status.coverage.stale_sources


def test_persistent_conflict_cannot_consume_the_only_proof_slot_forever(tmp_path, monkeypatch):
    sessions = tmp_path / "sessions"
    legacy, first, _ = corpus(sessions, 120)
    def other(path):
        def rename(text):
            return text.replace(THREAD, THREAD[:-1]+"2").replace(PAGE, PAGE[:-1]+"3")
        twin = path.with_name(rename(path.name))
        twin.write_text(rename(path.read_text()))
        return twin
    ancestor = other(legacy)
    second = other(first)
    capture(tmp_path)
    budget = 2 * first.stat().st_size
    legacy.unlink()
    ancestor.unlink()
    replace_with_tail(first, change=lambda b: b.replace(b'"/repo"', b'"/evil"'))
    replace_with_tail(second)
    monkeypatch.setattr(session_cache_refresh.session_history_requests, "HISTORY_EXTRA_READ_BUDGET", budget)
    for _ in range(3):
        capture(tmp_path)
    assert [e[-1] for e in events(tmp_path) if e[1] == ASTRA] == [25, 65]
    assert load_ledger_status(ledger_database_path(tmp_path)).coverage.stale_sources == 1


def test_failed_publication_rolls_back_rebind_together_with_generation(tmp_path, monkeypatch):
    from codex_usage import ledger_sync

    page, _, _ = prepare(tmp_path)
    old = events(tmp_path)
    def identity():
        with open_ledger(ledger_database_path(tmp_path), read_only=True) as db:
            return tuple(db.execute("""select p.source_inode, p.byte_offset, g.generation_id
                from parser_checkpoints p join ledger_sources s on p.file_key=s.source_key
                join ledger_generations g using(source_id) where p.file_key=? and g.status='trusted'""",
                (KEY,)).fetchone())
    original = identity()
    replace_with_tail(page)
    synchronize = ledger_sync.synchronize_parser_workset_in_transaction
    def fail(db, **kwargs):
        synchronize(db, **kwargs)
        raise RuntimeError("publication interrupted")
    with monkeypatch.context() as patch:
        patch.setattr(ledger_sync, "synchronize_parser_workset_in_transaction", fail)
        result = agent_capture.capture_once(tmp_path, request_kind="manual", max_workers=1)
        assert result.outcome == "failed" and "publication interrupted" in result.error
    assert identity() == original and events(tmp_path) == old
    capture(tmp_path)
    assert [e[-1] for e in events(tmp_path)] == [100, 20, 30, 25, 65]


@pytest.mark.parametrize("ordinal,total", [(4, 190), (6, 120), (None, 180)])
def test_conflicting_rollout_never_lowers_saved_counters(tmp_path, ordinal, total):
    page, _, _ = prepare(tmp_path)
    old = events(tmp_path)
    row = json.dumps(tokens(total, ordinal=ordinal)).encode()+b"\n"
    replace_with_tail(page, change=lambda prefix: prefix + row)
    assert capture(tmp_path).status.coverage.stale_sources
    assert events(tmp_path) == old
