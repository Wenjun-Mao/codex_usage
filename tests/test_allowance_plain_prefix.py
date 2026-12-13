"""Exactness and SQL-touch tests for the bounded plain quota prefix."""
from collections import Counter
from contextlib import closing
from dataclasses import replace
from datetime import UTC, datetime, timedelta
import os
import sqlite3

import pytest

from codex_usage import allowance_plain_prefix as packed
from codex_usage import allowance_prepared_cache as small
from codex_usage import ledger_schema
from codex_usage.allowance_models import QuotaObservation
from codex_usage.allowance_preparation import AllowancePreparation
from codex_usage.allowance_probe import QuotaRead
from codex_usage.allowance_queries import load_quota_evidence
from codex_usage.allowance_store import observation_key, store_observations, store_read
from codex_usage.history_quota_journal import TABLE as JOURNAL, generation
from codex_usage.ledger_schema import ReadOnlyLedgerConnection, open_ledger

ANCHOR = datetime(2026, 1, 15, 12, tzinfo=UTC)
OLD = ANCHOR - timedelta(days=10)
ENV = "CODEX_USAGE_QUOTA_PREFIX"


def point(stamp, used=15.0, *, plan="pro"):
    return QuotaObservation(stamp.isoformat(), "codex", "primary", plan, used, 10080, None)


@pytest.fixture(autouse=True)
def prepare_opt_in(monkeypatch):
    monkeypatch.setenv(ENV, "1")
    monkeypatch.setattr(packed, "MIN_ROWS", 8)
    monkeypatch.setattr(small, "MAX_POINTS", 0)
    packed.clear()
    small.clear()
    yield
    small.clear()
    packed.clear()


def seed(path, count=40):
    old = [point(OLD + timedelta(seconds=i), float(i % 60)) for i in range(count)]
    with open_ledger(path) as writer:
        store_observations(writer, old, source_key="ordinary", provenance="parsed")
        # A same-timestamp duplicate in a compressed source must retain its
        # insertion order, and a blob can expand past the cached boundary.
        stores = ((old[1], replace(old[1], timestamp=(ANCHOR-timedelta(hours=1)).isoformat())),
                  (old[7], replace(old[7], timestamp=(OLD+timedelta(days=1)).isoformat())))
        for index, group in enumerate(stores):
            store_observations(writer, group, source_key=f"blob-{index}", provenance="recovered")
        store_observations(writer, (old[1],), source_key="official", provenance="live")
        store_observations(writer, (old[5],), source_key="unknown", provenance="unknown-enum")
        store_observations(writer, [point(ANCHOR)], source_key="newest", provenance="live")
        writer.commit()
    return old


class _ObservedCursor:
    def __init__(self, rows, counts, label):
        self.rows, self.counts, self.label = rows, counts, label

    def __iter__(self):
        for row in self.rows:
            self.counts[self.label] += 1
            yield row

    def fetchall(self):
        return list(self)


class _Reader(ReadOnlyLedgerConnection):
    def execute(self, sql, parameters=()):
        result = super().execute(sql, parameters)
        normalized = " ".join(sql.lower().split())
        if "json_group_array(distinct provenance)" in normalized:
            if "where o.timestamp <" in normalized:
                plan = super().execute("explain query plan " + sql, parameters).fetchall()
                assert any("SEARCH o USING INTEGER PRIMARY KEY" in row[3] for row in plan), plan
            label = ("older_blobs" if "where o.timestamp <" in normalized else
                "suffix" if "where o.timestamp >=" in normalized else "full")
            return _ObservedCursor(result, self.counts, label)
        if "count(distinct p.provenance)" in normalized:
            self.counts["aggregate_guards"] += 1
        return result


def digestible(raw):
    points, origins, live = raw
    return (
        [tuple(p.to_dict().items()) for p in points],
        [(tuple(p.to_dict().items()), sorted(labels)) for p, labels in origins.items()],
        sorted(tuple(p.to_dict().items()) for p in live),
    )


def observed(path, monkeypatch, *, mode="1", prepared=True):
    results = []
    for selected_mode in (mode, ""):
        with monkeypatch.context() as local:
            local.setenv(ENV, selected_mode)
            local.setattr(ledger_schema, "ReadOnlyLedgerConnection", _Reader)
            with open_ledger(path, read_only=True) as reader:
                reader.counts = Counter()
                reader.execute("begin")
                raw = AllowancePreparation(reader).raw if prepared else load_quota_evidence(reader)
                results.append((digestible(raw), reader.counts))
    assert results[0][0] == results[1][0]
    return results[0][1]


@pytest.mark.parametrize("size", (40, 200))
def test_ordinary_appends_touch_only_the_fixed_raw_suffix_and_blobs(tmp_path, monkeypatch, size):
    path = tmp_path / "ledger.sqlite3"
    old = seed(path, size)
    assert observed(path, monkeypatch) == {"full": size + 3}
    before = packed._memo
    assert before.rows == size and before.size() <= packed.MAX_BYTES
    with open_ledger(path) as writer:
        # Same-time append with a distinct observation preserves SQLite ties.
        store_observations(writer, (point(ANCHOR, used=28.0), point(ANCHOR+timedelta(minutes=1))),
                           source_key="append", provenance="live")
        # Extend an old recovered row, adding a new source of its existing
        # label and a point later than the certified cutoff.
        future = replace(old[1], timestamp=(ANCHOR+timedelta(minutes=2)).isoformat())
        store_observations(writer, (future,), source_key="additional-recovery", provenance="recovered")
        writer.commit()
    assert observed(path, monkeypatch) == {"older_blobs": 2, "suffix": 3}
    assert packed._memo.blocks[0] is before.blocks[0]
    assert packed._memo.dependency[2] > before.dependency[2]
    assert observed(path, monkeypatch) == {"older_blobs": 2, "suffix": 3}


@pytest.mark.parametrize("fault", ("correction", "missing-receipt", "mixed-start", "epoch", "untracked", "lost-guard"))
def test_older_edits_and_lost_proofs_use_the_full_loader(tmp_path, monkeypatch, fault):
    path = tmp_path / "ledger.sqlite3"
    old = seed(path)
    observed(path, monkeypatch)
    before = packed._memo
    with open_ledger(path) as writer:
        stamp = point(ANCHOR + timedelta(seconds=1))
        store_observations(writer, (stamp,), source_key="append", provenance="live")
        if fault == "correction":
            writer.execute("update quota_observations set used_percent=99 where observation_key=?",
                           (observation_key(old[2]),))
        elif fault == "missing-receipt":
            writer.execute(f"delete from {JOURNAL} where generation=?", (generation(writer),))
        elif fault == "mixed-start":
            writer.execute(f"update {JOURNAL} set start='untrusted' where generation=?", (generation(writer),))
        elif fault == "lost-guard":
            writer.execute("drop trigger quota_replacement_guard_quota_provenance_insert")
        elif fault == "epoch":
            writer.execute("update dashboard_preparation_state set epoch='new-lineage'")
        else:
            writer.execute("drop trigger dashboard_preparation_quota_observations_update")
        writer.commit()
    seen = observed(path, monkeypatch)
    assert seen == {"full": 44}
    assert packed._memo is not before
    if fault in ("untracked", "lost-guard"):
        assert packed._memo is None


def test_first_price_receipt_only_discounts_its_exact_schema(tmp_path, monkeypatch):
    from codex_usage import allowance_usage_continuity as continuity

    path = tmp_path / "ledger.sqlite3"
    seed(path)
    assert observed(path, monkeypatch) == {"full": 43}
    with open_ledger(path) as writer:
        continuity.publish(writer)
        writer.commit()
    assert observed(path, monkeypatch) == {"older_blobs": 2, "suffix": 1}
    with open_ledger(path) as writer:
        writer.execute("create table unrelated(value text)")
        writer.commit()
    assert observed(path, monkeypatch) == {"full": 43}
    with open_ledger(path) as writer:
        writer.execute("drop trigger allowance_usage_continuity_append")
        writer.commit()
    assert observed(path, monkeypatch) == {"full": 43}
    assert packed._memo is None


@pytest.mark.parametrize("size", (40, 200))
def test_new_recovered_key_certifies_both_observation_and_label(tmp_path, monkeypatch, size):
    path = tmp_path / "ledger.sqlite3"
    seed(path, size)
    assert observed(path, monkeypatch) == {"full": size + 3}
    with open_ledger(path) as writer:
        store_observations(writer, [point(ANCHOR+timedelta(minutes=i), 56.0) for i in (1, 3)],
                           source_key="new-recovery", provenance="recovered")
        writer.commit()
    assert observed(path, monkeypatch) == {"older_blobs": 2, "suffix": 2}
    with open_ledger(path) as writer:
        store_observations(writer, [point(ANCHOR, 59.0), point(OLD, 59.0)],
                           source_key="backfill", provenance="recovered")
        writer.commit()
    assert observed(path, monkeypatch) == {"full": size + 5}


def test_replacement_guard_detects_hidden_replace_even_with_compensation(tmp_path, monkeypatch):
    path = tmp_path / "ledger.sqlite3"
    old = seed(path)
    observed(path, monkeypatch)
    initial = packed._memo
    with open_ledger(path) as writer:
        cut = initial.cutoff
        old_count = writer.execute("""select count(*) from quota_provenance p
            join quota_observations o using(observation_key) where o.timestamp < ?""", (cut,)).fetchone()[0]
        gone = writer.execute("""select rowid from quota_provenance
            where observation_key=? and provenance='live'""", (observation_key(old[1]),)).fetchone()[0]
        writer.execute("pragma recursive_triggers=off")
        writer.execute("insert or replace into quota_provenance(rowid,observation_key,source_key,provenance) values (?,?,?,?)",
                       (gone, observation_key(point(ANCHOR)), "replacement", "live"))
        # This normal certified duplicate compensates the *raw* association
        # count, but it cannot restore the lost older live label.
        store_observations(writer, (old[4],), source_key="redundant", provenance="parsed")
        unchanged = writer.execute("""select count(*) from quota_provenance p
            join quota_observations o using(observation_key) where o.timestamp < ?""", (cut,)).fetchone()[0]
        assert old_count == unchanged
        assert writer.execute(f"select max(start) from {JOURNAL}").fetchone()[0] == 1e300
        writer.commit()
    assert observed(path, monkeypatch) == {"full": 43}
    assert packed._memo.dependency[0] != initial.dependency[0]


def test_hidden_observation_replace_and_lexically_old_future_julian_value(tmp_path, monkeypatch):
    path = tmp_path / "ledger.sqlite3"
    old = seed(path)
    observed(path, monkeypatch)
    initial = packed._memo
    with open_ledger(path) as writer:
        writer.execute("pragma recursive_triggers=off")
        original = list(writer.execute("select * from quota_observations where observation_key=?",
                                       (observation_key(old[9]),)).fetchone())
        julian = writer.execute("select julianday(?)", ((ANCHOR+timedelta(minutes=2)).isoformat(),)).fetchone()[0]
        forged = f"{julian:.9e}"
        original[1:3] = [forged, forged]
        assert forged < initial.cutoff
        assert int(writer.execute("select strftime('%s',?)", (forged,)).fetchone()[0]) > initial.guard_until
        writer.execute("insert or replace into quota_observations values (?,?,?,?,?,?,?,?,?,?,?,?)", original)
        writer.commit()
    assert observed(path, monkeypatch, prepared=False) == {"full": 43}
    assert packed._memo is None


def test_plain_row_replacement_crossing_cutoff_changes_the_prefix_count(tmp_path, monkeypatch):
    path = tmp_path / "ledger.sqlite3"
    old = seed(path)
    observed(path, monkeypatch)
    initial = packed._memo
    with open_ledger(path) as writer:
        writer.execute("pragma recursive_triggers=off")
        values = list(writer.execute("select * from quota_observations where observation_key=?",
                                     (observation_key(old[9]),)).fetchone())
        moved = (ANCHOR+timedelta(minutes=2)).isoformat()
        values[1:3] = [moved, moved]
        writer.execute("insert or replace into quota_observations values (?,?,?,?,?,?,?,?,?,?,?,?)", values)
        writer.commit()
    assert observed(path, monkeypatch) == {"full": 43}
    assert packed._memo.rows == initial.rows - 1


def test_rollover_extends_prefix_then_same_generation_reuses_it(tmp_path, monkeypatch):
    path = tmp_path / "ledger.sqlite3"
    seed(path)
    observed(path, monkeypatch)
    before = packed._memo
    with open_ledger(path) as writer:
        preceding_cutoff = datetime.fromisoformat(before.cutoff).replace(tzinfo=UTC)
        store_observations(writer, (point(preceding_cutoff + timedelta(hours=4)),),
                           source_key="cutoff-day", provenance="parsed")
        store_observations(writer, (point(ANCHOR + timedelta(days=1)),),
                           source_key="new-day", provenance="live")
        writer.commit()
    # The first write is in the old suffix but close enough to reject its
    # journal proof. Establish the authoritative new cutoff.
    assert observed(path, monkeypatch) == {"full": 45}
    stable = packed._memo
    with open_ledger(path) as writer:
        store_observations(writer, (point(ANCHOR + timedelta(days=6)),),
                           source_key="later-day", provenance="live")
        writer.commit()
    assert observed(path, monkeypatch) == {"older_blobs": 2, "suffix": 3}
    assert packed._memo.cutoff > stable.cutoff
    assert len(packed._memo.blocks) == 2 and packed._memo.blocks[0] is stable.blocks[0]
    assert observed(path, monkeypatch) == {"older_blobs": 2, "suffix": 1}


def test_exact_only_policy_differs_after_generation_advances(tmp_path, monkeypatch):
    path = tmp_path / "ledger.sqlite3"
    seed(path)
    observed(path, monkeypatch, mode="exact")
    assert observed(path, monkeypatch, mode="exact") == {"older_blobs": 2, "suffix": 1}
    with open_ledger(path) as writer:
        store_observations(writer, (point(ANCHOR + timedelta(minutes=1)),),
                           source_key="append", provenance="live")
        writer.commit()
    assert observed(path, monkeypatch, mode="exact") == {"full": 44}


def test_unrelated_generation_and_process_reload_preserve_raw_result(tmp_path, monkeypatch):
    path = tmp_path / "ledger.sqlite3"
    seed(path)
    assert observed(path, monkeypatch) == {"full": 43}
    previous = packed._memo
    with open_ledger(path) as writer:
        # A failed newest quota probe affects status, while raw meter
        # observations and their provenance remain unchanged.
        store_read(writer, QuotaRead(ANCHOR.isoformat(), diagnostics="unavailable"), None)
        writer.commit()
    assert observed(path, monkeypatch) == {"older_blobs": 2, "suffix": 1}
    assert packed._memo.dependency[1] > previous.dependency[1]
    assert packed._memo.dependency[2] == previous.dependency[2]
    packed.clear()
    assert observed(path, monkeypatch) == {"full": 43}


def test_mixed_offset_suffix_disqualifies_the_memo(tmp_path, monkeypatch):
    path = tmp_path / "ledger.sqlite3"
    seed(path)
    observed(path, monkeypatch)
    with open_ledger(path) as writer:
        shifted = replace(point(ANCHOR), timestamp="2026-01-15T13:01:00+01:00")
        store_observations(writer, (shifted,), source_key="offset", provenance="live")
        writer.commit()
    assert observed(path, monkeypatch) == {"full": 44}
    assert packed._memo is None


def test_read_without_a_pinned_read_only_snapshot_cannot_advance_the_memo(tmp_path, monkeypatch):
    path = tmp_path / "ledger.sqlite3"
    seed(path)
    observed(path, monkeypatch)
    memo = packed._memo
    with open_ledger(path) as writer:
        old_count = len(load_quota_evidence(writer)[0])
        store_observations(writer, (point(ANCHOR + timedelta(minutes=1)),),
                           source_key="uncommitted", provenance="live")
        assert len(load_quota_evidence(writer)[0]) == old_count + 1
        assert packed._memo is memo
        writer.rollback()
    assert observed(path, monkeypatch) == {"older_blobs": 2, "suffix": 1}


def test_replacement_inode_cannot_reuse_previous_prefix(tmp_path, monkeypatch):
    path = tmp_path / "ledger.sqlite3"
    old = seed(path)
    observed(path, monkeypatch)
    prior = packed._memo
    replacement = tmp_path / "incoming.sqlite3"
    with open_ledger(path, read_only=True) as reader, closing(sqlite3.connect(replacement)) as writer:
        reader.backup(writer)
    with open_ledger(replacement) as writer:
        writer.execute("update quota_observations set used_percent=88 where observation_key=?",
                       (observation_key(old[2]),))
        writer.commit()
    os.replace(replacement, path)
    assert observed(path, monkeypatch) == {"full": 43}
    assert packed._memo.identity[2] != prior.identity[2]


def test_packed_corruption_and_budget_miss_are_disposable(tmp_path, monkeypatch):
    path = tmp_path / "ledger.sqlite3"
    seed(path)
    observed(path, monkeypatch)
    prior = packed._memo
    corrupt = replace(prior.blocks[0], codes=b"")
    monkeypatch.setattr(packed, "_memo", replace(prior, blocks=(corrupt,)))
    assert observed(path, monkeypatch) == {"older_blobs": 2, "full": 43}
    packed.clear()
    monkeypatch.setattr(packed, "MAX_BYTES", 512)
    assert observed(path, monkeypatch) == {"full": 43}
    assert packed._memo is None
