from dataclasses import replace
import json
import sqlite3

import pytest

from codex_usage.agent_capture import capture_once
from codex_usage.agent_paths import ledger_database_path
from codex_usage.ledger_schema import open_ledger
from codex_usage.ledger_sync import synchronize_parser_workset
from codex_usage.parser import parse_session_append, parse_session_generation
from codex_usage.session_parser_models import parser_state_from_json, parser_state_to_json
from codex_usage.speed_recovery import run_speed_recovery_slice
from codex_usage.agent_rebuild import rebuild_stale_source_slice, stale_source_keys
from speed_test_support import AT, append_rows, response, write_source


@pytest.fixture(autouse=True)
def no_quota(monkeypatch):
    monkeypatch.setattr("codex_usage.agent_capture.capture_quota_read", lambda *a: None)


@pytest.mark.parametrize("reverse", [False, True])
def test_duplicate_equivalence_and_conflicts_are_order_independent(tmp_path, reverse):
    for task, seconds in ([('a', 2), ('b', 4)] if reverse else [('a', 4), ('b', 2)]):
        write_source(tmp_path, task=task, seconds=seconds)
    assert capture_once(tmp_path, request_kind="manual", max_workers=1).outcome == "success"
    with open_ledger(ledger_database_path(tmp_path)) as connection:
        assert connection.execute("select count(*) from ledger_speed_identities where conflict=1").fetchone()[0] == 5
    write_source(tmp_path, task="a", seconds=2)
    write_source(tmp_path, task="b", seconds=2)
    assert capture_once(tmp_path, request_kind="manual", max_workers=1).outcome == "success"
    db = ledger_database_path(tmp_path)
    for key in stale_source_keys(db):
        assert rebuild_stale_source_slice(tmp_path, key, max_bytes=16 * 1024 * 1024).complete
    with open_ledger(ledger_database_path(tmp_path)) as connection:
        assert connection.execute("select count(*) from ledger_speed_identities where conflict=0").fetchone()[0] == 5


def test_additive_schema_five_ten_upgrade_keeps_usage_and_private_backup(tmp_path):
    write_source(tmp_path)
    capture_once(tmp_path, request_kind="manual", max_workers=1)
    db = ledger_database_path(tmp_path)
    from ledger_writer_test_support import make_legacy_writer_fixture
    make_legacy_writer_fixture(db, version=5)
    with sqlite3.connect(db) as connection:
        usage = connection.execute("select * from ledger_usage_events order by event_id").fetchall()
        checkpoints = connection.execute("select * from parser_checkpoints").fetchall()
        for table in ("ledger_speed_identities", "ledger_speed_facts", "speed_recovery", "speed_report_cache", "speed_html_cache", "speed_cache_facts", "speed_cache_tools", "speed_cache_uncertain_tools", "speed_cache_dirty"):
            connection.execute(f"drop table {table}")
        connection.execute("update ledger_meta set value='5' where key='schema_version'")
        connection.execute("update schema_meta set value='10' where key='schema_version'")
        connection.commit()
    with open_ledger(db) as connection:
        assert [tuple(r) for r in connection.execute("select * from ledger_usage_events order by event_id")] == usage
        assert [tuple(r) for r in connection.execute("select * from parser_checkpoints")] == checkpoints
        monetary_revision = connection.execute("select value from ledger_meta where key='ledger_revision'").fetchone()[0]
    backups = list(db.parent.glob("*.schema-5-backup-*"))
    assert backups and backups[0].stat().st_mode & 0o777 == 0o700
    assert (backups[0] / "ledger.sqlite3").stat().st_mode & 0o777 == 0o600
    assert run_speed_recovery_slice(db).changed
    with open_ledger(db) as connection:
        assert connection.execute("select value from ledger_meta where key='ledger_revision'").fetchone()[0] == monetary_revision
        assert [tuple(r) for r in connection.execute("select * from ledger_usage_events order by event_id")] == usage
        assert connection.execute("select count(*) from ledger_speed_facts where reason='' ").fetchone()[0] == 5
    assert synchronize_parser_workset(db)[1] is False


def test_legacy_timing_checkpoint_starts_unsafe(tmp_path):
    path = write_source(tmp_path, count=1)
    lines = path.read_bytes().splitlines(keepends=True)
    first = parse_session_generation(path, stop_offset=sum(map(len, lines[:3])))
    value = json.loads(parser_state_to_json(first.checkpoint.state))
    value.pop("speed_state")
    checkpoint = replace(first.checkpoint, state=parser_state_from_json(json.dumps(value), path))
    appended = parse_session_append(path, checkpoint, stop_offset=path.stat().st_size)
    assert appended.speed_facts[0].reason == "incomplete_response_boundary"


@pytest.mark.parametrize("content_size", [20, 10000, 100000])
@pytest.mark.parametrize("metadata", [{"turn_id": "turn-0"}, None, {"turn_id": None}])
def test_valid_long_metadata_matches_whole_object_full_append_and_recovery(tmp_path, content_size, metadata):
    from codex_usage.speed_parser import SpeedParser
    from codex_usage.session_parser_models import parser_state_to_json, parser_state_from_json
    path = write_source(tmp_path, count=0)
    rows = response()
    output = rows[3]
    output["payload"]["content"] = [{"text": "private-output-" * content_size}]
    output["payload"]["internal_chat_message_metadata_passthrough"] = metadata
    rows[3] = {"timestamp": output["timestamp"], "type": output["type"], "payload": output["payload"]}
    append_rows(path, rows)
    full = parse_session_generation(path)
    whole = SpeedParser()
    for row in rows:
        whole.observe(row, "gpt-6.1-sol", "turn-0")
    whole.finish(full.records[0], 0, full.metadata.cli_version)
    assert whole.facts == list(full.speed_facts) and not full.speed_facts[0].reason
    lines = path.read_bytes().splitlines(keepends=True)
    first = parse_session_generation(path, stop_offset=sum(map(len, lines[:5])))
    second = parse_session_append(path, first.checkpoint, stop_offset=path.stat().st_size)
    assert first.speed_facts + second.speed_facts == full.speed_facts
    chunk = parse_session_generation(path, max_bytes=8000, strict_byte_budget=True)
    facts = list(chunk.speed_facts)
    while chunk.checkpoint.byte_offset < path.stat().st_size:
        value = parser_state_to_json(chunk.checkpoint.state)
        assert len(value) < 12000 and "private-output" not in value
        checkpoint = replace(chunk.checkpoint, state=parser_state_from_json(value, path))
        chunk = parse_session_append(path, checkpoint, stop_offset=path.stat().st_size,
                                     max_bytes=8000, strict_byte_budget=True)
        facts.extend(chunk.speed_facts)
    assert facts == whole.facts


def test_malformed_info_does_not_stall_accounting_or_fair_recovery(tmp_path, monkeypatch):
    from datetime import timedelta
    from codex_usage.session_cache import refresh_cached_session_data
    from codex_usage.speed_parser import SpeedParser
    from test_speed_recovery import downgrade_timing
    path = write_source(tmp_path, task="recent", count=1)
    append_rows(path, [{"type": "event_msg", "timestamp": (AT + timedelta(seconds=3)).isoformat(),
        "payload": {"type": "token_count", "info": ["invalid"]}}])
    older = write_source(tmp_path, task="older", count=0, at=AT - timedelta(days=1))
    append_rows(older, response(at=AT - timedelta(days=1), response_id="older-response"))
    db = ledger_database_path(tmp_path)
    with open_ledger(db):
        pass
    with monkeypatch.context() as legacy:
        legacy.setattr(SpeedParser, "observe", lambda *args: None)
        refresh_cached_session_data([tmp_path / "sessions"], cache_database_path=db, max_workers=1)
    synchronize_parser_workset(db)
    downgrade_timing(db)
    with open_ledger(db) as connection:
        before = [tuple(r) for r in connection.execute("select * from ledger_usage_events order by event_id")]
    assert len(before) == 2
    for _ in range(2):
        assert run_speed_recovery_slice(db).sources == 1
    with open_ledger(db) as connection:
        assert connection.execute("select count(*) from speed_recovery where served>0").fetchone()[0] == 2
        assert connection.execute("select count(*) from ledger_speed_facts where reason='' ").fetchone()[0] == 2
        assert [tuple(r) for r in connection.execute("select * from ledger_usage_events order by event_id")] == before
