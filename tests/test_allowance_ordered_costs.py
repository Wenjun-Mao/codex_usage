"""Exact ordered allowance replay on repeated captures and safe fallback."""
from datetime import timedelta
import json
from unittest.mock import patch

import pytest

from codex_usage import allowance_index, allowance_ordered_costs, allowance_queries
from codex_usage.aggregation import value_records
from codex_usage.allowance_costs import allowance_cost_components
from codex_usage.ledger_queries import query_ledger_records
from codex_usage.ledger_schema import increment_ledger_revision, ledger_revision, open_ledger
from codex_usage.models import TokenUsage
from codex_usage.pricing import estimate_cost
from test_allowance_window_cache import AT, add_event, breakdown_home


def compare(path, *, now=AT, trust_prices=None):
    with open_ledger(path, read_only=True) as reader:
        reader.execute("begin")
        status = allowance_queries.allowance_status(reader, now=now)
        expected = allowance_queries.build_allowance_report(reader, status=status)
        statements = []
        reader.set_trace_callback(statements.append)
        with patch.object(allowance_index, "_price_missing_events",
                          wraps=allowance_index._price_missing_events) as prices:
            result = allowance_index.indexed_allowance_report(reader, path, revision=ledger_revision(reader),
                pricing_revision="ordered-cost-tests", coverage_complete=True, status=status)
        assert result == expected
        if trust_prices is not None:
            assert prices.call_args.kwargs["trust_cache"] is trust_prices
        return [call.kwargs["start_us"] for call in prices.call_args_list], [
            query for query in statements if "select e.timestamp_us, c.total_usd" in query]


def revise(path):
    with open_ledger(path) as writer:
        increment_ledger_revision(writer)
        writer.commit()


@pytest.mark.parametrize("days", (8, 32))
def test_fixed_append_replays_only_affected_hours(tmp_path, days):
    path = breakdown_home(tmp_path, projects=2, days=days, extended=True)
    assert compare(path)[0] == [None]
    revise(path)
    assert compare(path) == ([], [])

    for hour in (1, 2):
        stamp = AT + timedelta(hours=hour, minutes=10)
        with open_ledger(path) as writer:
            previous = writer.execute("select count(*) from ledger_usage_events").fetchone()[0]
            add_event(writer, stamp)
            # A second event at the boundary must enter the same exact sort.
            add_event(writer, stamp)
            increment_ledger_revision(writer)
            writer.commit()
            assert writer.execute("select count(*) from ledger_usage_events").fetchone()[0] - previous == 2
        bounds, queries = compare(path, now=stamp)
        boundary = int(stamp.replace(minute=0).timestamp()) * 1_000_000
        assert bounds == [boundary]
        assert len(queries) == 1 and f"e.timestamp_us >= {boundary}" in queries[0]


def test_correction_backfill_and_missing_publication_remain_exact(tmp_path):
    path = breakdown_home(tmp_path, projects=2, days=12, extended=True)
    compare(path)
    with open_ledger(path) as writer:
        event_id = writer.execute("select event_id from ledger_usage_events order by timestamp_us limit 1").fetchone()[0]
        writer.execute("""update ledger_usage_events set input_tokens=input_tokens+700,
            total_tokens=total_tokens+700 where event_id=?""", (event_id,))
        add_event(writer, AT - timedelta(days=40))
        increment_ledger_revision(writer)
        writer.commit()
    bound = compare(path)[0][0]
    assert bound < int((AT - timedelta(days=39)).timestamp() * 1_000_000)
    revise(path)
    assert compare(path) == ([], [])

    # An older publisher consumes its dirty span and replaces the same pace
    # row without a marker. Any process-local prefix must then be discarded.
    with open_ledger(path) as writer:
        writer.execute("update allowance_report_cache set report_json=? where pricing_revision like '%:pace-state'",
                       (json.dumps({"paces": []}),))
        increment_ledger_revision(writer)
        writer.commit()
    assert compare(path)[0] == [None]

    # Restart/eviction uses the full authoritative ordered scan.
    allowance_ordered_costs.remember(None)
    revise(path)
    assert compare(path)[0] == [None]


@pytest.mark.parametrize("later_append", (False, True))
@pytest.mark.parametrize("restart", (False, True))
def test_missing_usage_receipt_reprices_and_refits_before_reuse(tmp_path, later_append, restart):
    path = breakdown_home(tmp_path, projects=2, days=12, extended=True)
    compare(path)
    with open_ledger(path) as writer:
        old = writer.execute("""select event_id,pricing_revision,total_usd,unpriced_tokens
            from allowance_event_costs join ledger_usage_events using(event_id)
            order by timestamp_us limit 1""").fetchone()
        writer.execute("""update ledger_usage_events set input_tokens=input_tokens+999999999,
            total_tokens=total_tokens+999999999 where event_id=?""", (old[0],))
        writer.execute("delete from allowance_window_dirty where kind='usage'")
        writer.execute("""update quota_observations set used_percent=used_percent+0.01
            where rowid=(select min(rowid) from quota_observations)""")
        # Simulate a stale derived input as well as the missing mutation span.
        writer.execute("insert or replace into allowance_event_costs values (?,?,?,?)", tuple(old))
        if later_append:
            add_event(writer, AT + timedelta(hours=1))
        increment_ledger_revision(writer)
        writer.commit()
    if restart:
        allowance_ordered_costs.remember(None)
    assert compare(path, trust_prices=False)[0] == [None]
    assert_exact_prefix(path)
    # The repaired snapshot can safely satisfy a later quota-only revision.
    revise(path)
    assert compare(path) == ([], [])


def test_missing_independent_tracking_rebuilds_under_a_new_epoch(tmp_path):
    from codex_usage import allowance_usage_continuity as continuity

    path = breakdown_home(tmp_path, projects=2, days=8, extended=True)
    compare(path)
    with open_ledger(path) as writer:
        previous = continuity.read(writer)[1].epoch
        for name in continuity.definitions():
            writer.execute(f"drop trigger {name}")
        writer.execute(f"drop table {continuity.TABLE}")
        add_event(writer, AT + timedelta(hours=1))
        increment_ledger_revision(writer)
        writer.commit()
    assert compare(path, trust_prices=False)[0] == [None]
    with open_ledger(path, read_only=True) as reader:
        assert continuity.read(reader)[1].epoch != previous
    assert_exact_prefix(path)


def assert_exact_prefix(path):
    with open_ledger(path, read_only=True) as reader:
        valued = sorted(value_records(query_ledger_records(reader)), key=lambda item: item.record.timestamp)
    expected_cost, expected_unknown = 0.0, 0
    actual = allowance_ordered_costs._published.prefix
    assert len(actual.times) == len(valued)
    for i, item in enumerate(valued):
        record = item.record
        cost, unknown = allowance_cost_components(item.summary.cost, model=record.model,
            at=record.timestamp, total_tokens=record.usage.total_tokens)
        expected_cost += cost
        expected_unknown += unknown
        assert actual.costs[i + 1].hex() == expected_cost.hex()
        assert actual.unpriced[i + 1] == expected_unknown


def test_tied_prices_replay_in_source_order_after_rekeying_at_hour_boundary(tmp_path):
    path = breakdown_home(tmp_path, projects=3, days=8, extended=True)
    compare(path)
    prior = allowance_ordered_costs._published.prefix.costs[-1]
    stamp = AT + timedelta(hours=5)
    model = "gpt-6.1-sol"

    def price(n):
        usage = TokenUsage(n, 0, 0, 0, 0, n)
        return allowance_cost_components(estimate_cost(usage, model, at=stamp),
                                         model=model, at=stamp, total_tokens=n)[0]

    big_tokens = 10**17
    big = price(big_tokens)
    small = [(i, price(i)) for i in range(1, 300)]
    a, b = next((a, b) for a in small for b in small if a != b and
                ((prior + big) + a[1]) + b[1] != ((prior + a[1]) + b[1]) + big)
    with open_ledger(path) as writer:
        sources = writer.execute("""select source_id,generation_id from ledger_generations
            join ledger_sources using(source_id) where status='trusted' order by source_key limit 3""").fetchall()
        model_id = writer.execute("select model_id from ledger_models where model_key=?", (model,)).fetchone()[0]
        for source, count in zip(sources, (big_tokens, a[0], b[0]), strict=True):
            event = dict(writer.execute("""select * from ledger_usage_events
                where generation_id=? order by source_record_index desc limit 1""", (source[1],)).fetchone())
            event.pop("event_id")
            event.update(timestamp=stamp.isoformat(), timestamp_us=int(stamp.timestamp())*1_000_000,
                         source_record_index=event["source_record_index"]+1, model_id=model_id,
                         input_tokens=count, cached_input_tokens=0, cache_write_input_tokens=0,
                         output_tokens=0, reasoning_output_tokens=0, total_tokens=count)
            writer.execute(f"insert into ledger_usage_events ({','.join(event)}) values ({','.join('?' for _ in event)})",
                           tuple(event.values()))
        increment_ledger_revision(writer)
        writer.commit()
    assert compare(path, now=stamp)[0][0] is not None
    assert_exact_prefix(path)
    before = allowance_ordered_costs._published.prefix.costs[-1]
    with open_ledger(path) as writer:
        writer.execute("update ledger_sources set source_key='zzzz-synthetic-tie' where source_id=?", (sources[0][0],))
        increment_ledger_revision(writer)
        writer.commit()
    assert compare(path, now=stamp)[0][0] is not None
    assert_exact_prefix(path)
    assert before.hex() != allowance_ordered_costs._published.prefix.costs[-1].hex()
