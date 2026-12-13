"""Synthetic same-revision database swaps across pinned report readers."""

from contextlib import closing
from datetime import timedelta
import os
from shutil import copyfile
import sqlite3

import pytest

from codex_usage import agent_reports, allowance_ordered_costs, allowance_prepared_cache, breakdown_reports, ledger_schema
from codex_usage.allowance_index import indexed_allowance_report
from codex_usage.allowance_preparation import AllowancePreparation
from codex_usage.allowance_queries import allowance_status, build_allowance_report, load_quota_evidence
from codex_usage.dashboard_preparation_tracking import token
from codex_usage.ledger_schema import ReadOnlyLedgerConnection, ledger_revision, open_ledger
from codex_usage.ledger_snapshot_identity import snapshot_file
from test_usage_breakdown import AT, breakdown_home, render


def rollback_journal(path):
    with closing(sqlite3.connect(path)) as connection:
        assert connection.execute("pragma journal_mode=delete").fetchone()[0] == "delete"


def clone_pair(home):
    original = breakdown_home(home, projects=1, days=1, extended=True)
    replacement = original.with_name("replacement.sqlite3")
    rollback_journal(original)
    copyfile(original, replacement)
    states = []
    for path, amount in ((original, 21), (replacement, 43)):
        with open_ledger(path) as writer:
            writer.execute("""update quota_observations set used_percent=? where rowid=(
                           select rowid from quota_observations order by timestamp, rowid limit 1)""", (amount,))
            writer.execute("""update ledger_usage_events set input_tokens=input_tokens+?, total_tokens=total_tokens+?
                           where event_id=(select min(event_id) from ledger_usage_events)""", (amount, amount))
            writer.commit()
            states.append((ledger_revision(writer), token(writer), writer.execute("pragma schema_version").fetchone()[0]))
        rollback_journal(path)
    assert states[0] == states[1]
    return original, replacement, states[0][0]


@pytest.fixture(autouse=True)
def clear_raw_memos():
    allowance_prepared_cache.clear()
    allowance_ordered_costs.remember(None)
    yield
    allowance_prepared_cache.clear()
    allowance_ordered_costs.remember(None)


@pytest.mark.skipif(os.name == "nt", reason="Windows may deny replacing an open database file")
def test_matching_stamp_and_ambiguous_connect(tmp_path, monkeypatch):
    path = tmp_path / "ledger # %.sqlite3"
    replacement = path.with_name("replacement.sqlite3")
    with open_ledger(path) as writer:
        assert ledger_revision(writer) == 0
    rollback_journal(path)
    copyfile(path, replacement)
    with open_ledger(path, read_only=True) as reader:
        assert snapshot_file(reader) is None
        reader.execute("begin")
        assert snapshot_file(reader).matches(path)
        assert ledger_revision(reader) == 0
    missing = tmp_path / "missing.sqlite3"
    with pytest.raises(sqlite3.OperationalError), open_ledger(missing, read_only=True):
        pytest.fail("A missing ledger opened read-only")
    assert not missing.exists()

    connect = sqlite3.connect

    def replace_after_connect(*args, **kwargs):
        connection = connect(*args, **kwargs)
        os.replace(replacement, path)
        return connection

    monkeypatch.setattr(ledger_schema.sqlite3, "connect", replace_after_connect)
    with open_ledger(path, read_only=True) as reader:
        reader.execute("begin")
        assert snapshot_file(reader) is None
        assert ledger_revision(reader) == 0


def test_manual_read_only_connection_remains_exact_without_reuse(tmp_path):
    path = breakdown_home(tmp_path, projects=1, days=1)
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, factory=ReadOnlyLedgerConnection)) as reader:
        reader.row_factory = sqlite3.Row
        reader.execute("begin")
        assert snapshot_file(reader) is None
        assert AllowancePreparation(reader).raw[0] == tuple(load_quota_evidence(reader)[0])
        assert allowance_prepared_cache._raw is None


@pytest.mark.skipif(os.name == "nt", reason="Windows may deny replacing an open database file")
def test_after_pin_old_raw_and_priced_values_cannot_publish_to_replacement(tmp_path):
    path, replacement, revision = clone_pair(tmp_path)
    with open_ledger(path, read_only=True) as old:
        old.execute("begin")
        assert ledger_revision(old) == revision
        assert snapshot_file(old) is not None
        os.replace(replacement, path)
        assert snapshot_file(old) is None
        assert AllowancePreparation(old).raw[0][0].used_percent == 21
        status = allowance_status(old, now=AT)
        assert indexed_allowance_report(old, path, revision=revision, pricing_revision="pinned-test",
            coverage_complete=True, status=status) == build_allowance_report(old, status=status)
        assert allowance_prepared_cache._raw is None
        assert allowance_ordered_costs._published is None

    with open_ledger(path, read_only=True) as reader:
        reader.execute("begin")
        assert ledger_revision(reader) == revision
        assert not reader.execute("select 1 from allowance_event_costs limit 1").fetchone()
        assert not reader.execute("select 1 from allowance_report_cache limit 1").fetchone()
        assert AllowancePreparation(reader).raw[0][0].used_percent == 43
        status = allowance_status(reader, now=AT)
    # The read transaction above used rollback journaling to permit the swap.
    # Restore the ordinary WAL path before testing live cache publication.
    with open_ledger(path):
        pass
    with open_ledger(path, read_only=True) as reader:
        reader.execute("begin")
        assert indexed_allowance_report(reader, path, revision=revision, pricing_revision="pinned-test",
            coverage_complete=True, status=status) == build_allowance_report(reader, status=status)
    assert allowance_ordered_costs._published is not None
    assert allowance_ordered_costs._published.identity[0].matches(path)


@pytest.mark.skipif(os.name == "nt", reason="Windows may deny replacing an open database file")
def test_report_swap_fences_allowance_html_speed_and_breakdown(tmp_path, monkeypatch):
    path, replacement, revision = clone_pair(tmp_path)
    real_status = breakdown_reports.query_ledger_status
    swapped = False

    def replace_after_status(connection, **kwargs):
        nonlocal swapped
        status = real_status(connection, **kwargs)
        if not swapped:
            assert snapshot_file(connection) is not None
            os.replace(replacement, path)
            swapped = True
        return status

    monkeypatch.setattr(breakdown_reports, "query_ledger_status", replace_after_status)
    old = render(tmp_path)
    assert swapped and old.ledger_revision == revision and old.breakdown_navigation["actions"]
    tables = ("allowance_report_cache", "rendered_reports", "speed_html_cache")
    with open_ledger(path, read_only=True) as reader:
        assert all(reader.execute(f"select count(*) from {table}").fetchone()[0] == 0 for table in tables)
    with open_ledger(path):
        pass
    fresh = render(tmp_path)
    assert fresh.ledger_revision == revision and fresh.html != old.html
    assert render(tmp_path).cache_hit
    with open_ledger(path, read_only=True) as reader:
        assert all(reader.execute(f"select count(*) from {table}").fetchone()[0] > 0 for table in tables)


def test_base_html_writer_binds_the_destination_after_open(tmp_path, monkeypatch):
    path, replacement, revision = clone_pair(tmp_path)
    with open_ledger(path, read_only=True) as reader:
        reader.execute("begin")
        source = snapshot_file(reader)
    real_open = ledger_schema.open_ledger

    def replace_before_writer_open(candidate, **kwargs):
        os.replace(replacement, path)
        return real_open(candidate, **kwargs)

    monkeypatch.setattr(ledger_schema, "open_ledger", replace_before_writer_open)
    agent_reports._store_cached_reports(path, revision, {"stale": "old HTML"}, source_file=source)
    with real_open(path, read_only=True) as reader:
        assert ledger_revision(reader) == revision
        assert agent_reports._load_cached_report(reader, "stale") is None


@pytest.mark.skipif(os.name == "nt", reason="Windows may deny replacing an open database file")
@pytest.mark.parametrize("mode", ("exact", "1"))
def test_optional_plain_memo_rejects_same_generation_file_swap(tmp_path, monkeypatch, mode):
    from codex_usage import allowance_plain_prefix as plain
    plain.clear()
    monkeypatch.setenv("CODEX_USAGE_QUOTA_PREFIX", mode)
    monkeypatch.setattr(plain, "MIN_ROWS", 1)
    path, replacement, revision = clone_pair(tmp_path)
    with open_ledger(path, read_only=True) as old:
        old.execute("begin")
        assert ledger_revision(old) == revision
        os.replace(replacement, path)
        assert load_quota_evidence(old)[0][0].used_percent == 21
        assert plain._memo is None
    with open_ledger(path, read_only=True) as reader:
        reader.execute("begin")
        assert load_quota_evidence(reader)[0][0].used_percent == 43
        assert plain._memo is not None
        assert plain._memo.cutoff >= (AT - timedelta(days=4)).isoformat()
    plain.clear()
