"""Certify and reuse exact quota grouping across ordinary capture mutations."""
from dataclasses import replace
from datetime import timedelta, timezone
from unittest.mock import patch

import pytest

from codex_usage import allowance_pace_groups, allowance_prepared_cache
from codex_usage.allowance_models import QuotaObservation
from codex_usage.allowance_preparation import AllowancePreparation
from codex_usage.allowance_store import store_observations
from codex_usage.dashboard_preparation_tracking import token
from codex_usage.history_quota_journal import prefix_unchanged
from codex_usage.ledger_schema import open_ledger
from test_allowance_window_cache import AT


def point(offset, *, used=10, slot="primary", plan="pro", duration=10080):
    at = AT + timedelta(minutes=offset)
    return QuotaObservation(at.isoformat(), "codex", slot, plan, used, duration,
                            int((AT + timedelta(days=7)).timestamp()), 2)


def write(path, rows, *, source="original", provenance="parsed"):
    with open_ledger(path) as writer:
        store_observations(writer, rows, source_key=source, provenance=provenance)
        writer.commit()
        return token(writer)


def prepared(path, *, reuse):
    allowance_prepared_cache.clear()
    with open_ledger(path, read_only=True) as reader:
        reader.execute("begin")
        evidence = AllowancePreparation(reader, reuse_history=reuse)
        actual = evidence.pace({("codex", 300), ("codex", 10080)})
        if reuse:
            with open_ledger(path) as writer:
                evidence.history_cache.finish(writer)
                writer.commit()
        return actual


@pytest.mark.parametrize("size", [120, 480])
def test_sorted_groups_replay_only_new_tail_at_two_history_sizes(tmp_path, size):
    path = tmp_path / "ledger.sqlite3"
    rows = [point(i, used=i % 61) for i in range(size)]
    # An older compressed row creates a genuinely interleaved raw order.
    compressed = tuple(point(i, used=61, slot="secondary") for i in (3, 17, 79))
    write(path, rows)
    write(path, compressed, source="recover", provenance="recovered")
    prepared(path, reuse=True)
    for end in (size + 1, size + 5):
        write(path, (point(end, used=61, slot="secondary"),), source="recover", provenance="recovered")
        write(path, (point(end, used=20, duration=300, plan="plus"),))
        expected = prepared(path, reuse=False)
        with patch.object(allowance_pace_groups, "_sort_groups",
                          wraps=allowance_pace_groups._sort_groups) as sort:
            actual = prepared(path, reuse=True)
        assert actual == expected
        assert [len(call.args[0]) for call in sort.call_args_list] == [1, 1]

    # A new conflict at the previous endpoint can change group membership.
    write(path, (point(size + 5, used=45),))
    expected = prepared(path, reuse=False)
    with patch.object(allowance_pace_groups, "_sort_groups",
                      wraps=allowance_pace_groups._sort_groups) as sort:
        assert prepared(path, reuse=True) == expected
    assert any(len(call.args[0]) >= size for call in sort.call_args_list)


def test_recovered_append_origin_and_mixed_offset_backfill_are_certified_exactly(tmp_path):
    path = tmp_path / "ledger.sqlite3"
    old = point(0)
    first = write(path, (old,), provenance="recovered")
    # A duplicate association to the same source makes no product mutation.
    assert write(path, (old,), provenance="recovered") == first
    newer = point(20)
    advanced = write(path, (newer,), source="replica", provenance="recovered")
    with open_ledger(path, read_only=True) as reader:
        assert prefix_unchanged(reader, first, advanced, old.timestamp_seconds)
        assert not prefix_unchanged(reader, first, advanced, newer.timestamp_seconds)
    earlier = replace(point(-30), timestamp=(AT - timedelta(minutes=30))
                      .astimezone(timezone(timedelta(hours=4))).isoformat())
    mutated = write(path, (earlier,), provenance="recovered")
    with open_ledger(path, read_only=True) as reader:
        assert not prefix_unchanged(reader, advanced, mutated, old.timestamp_seconds)
        assert not prefix_unchanged(reader, advanced, mutated, newer.timestamp_seconds)
