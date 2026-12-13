"""The partial live-source index is additive, disposable and independent of quota values."""
from datetime import UTC, datetime, timedelta

from codex_usage.allowance_models import QuotaObservation
from codex_usage.allowance_probe import QuotaRead
from codex_usage.allowance_queries import allowance_status
from codex_usage.allowance_store import store_observations, store_read
from codex_usage.dashboard_preparation_tracking import token
from codex_usage.ledger_schema import ledger_revision, open_ledger


def test_legacy_no_index_live_lookup_ties_and_failed_probe(tmp_path):
    path = tmp_path / "ledger.sqlite3"
    now = datetime(2026, 11, 23, 18, tzinfo=UTC)
    stamp = now.isoformat()
    later = (now + timedelta(seconds=15)).isoformat()
    original = (QuotaObservation(stamp, "codex", "secondary", "pro", 55.0, 10080, None),
                QuotaObservation(stamp, "codex", "primary", "pro", 20.0, 10080, None))
    with open_ledger(path) as writer:
        store_read(writer, QuotaRead(stamp, "pro", original), None)
        store_read(writer, QuotaRead(later, diagnostics="probe_unavailable"), None)
        # Neither a recovered point nor a parsed association can turn a
        # failed live probe into a new successful reading.
        store_observations(writer, original, source_key="read:2", provenance="parsed")
        writer.execute("drop index quota_live_source_idx")
        writer.commit()
        before = ledger_revision(writer), token(writer)
        old_cookie = writer.execute("pragma schema_version").fetchone()[0]
    with open_ledger(path, read_only=True) as reader:
        legacy = allowance_status(reader, now=now)
        assert legacy["probe_status"] == "stale"
        assert legacy["last_probe_at"] == later and legacy["last_observed_at"] == stamp
        assert [b["slot"] for b in legacy["active_buckets"]] == ["secondary", "primary"]
        assert reader.execute("pragma schema_version").fetchone()[0] == old_cookie
    for _ in range(2):
        with open_ledger(path) as writer:
            assert writer.execute("pragma schema_version").fetchone()[0] == old_cookie + 1
            assert (ledger_revision(writer), token(writer)) == before
            assert allowance_status(writer, now=now) == legacy
            statements = []
            writer.set_trace_callback(statements.append)
            allowance_status(writer, now=now)
            writer.set_trace_callback(None)
            lookups = [sql for sql in statements if "quota_provenance" in sql]
            assert len(lookups) == 2
            for query in lookups:
                plan = writer.execute("explain query plan " + query).fetchall()
                assert any("quota_live_source_idx" in row[3] for row in plan)
