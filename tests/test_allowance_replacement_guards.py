"""Recovery paths must not certify stale allowance data under fresh receipts."""
from datetime import timedelta

import pytest

from codex_usage.agent_reports import render_ledger_report
from codex_usage.dashboard_preparation_tracking import token
from codex_usage.history_quota_journal import prefix_unchanged
from codex_usage.ledger_schema import increment_ledger_revision, open_ledger
from test_allowance_ordered_costs import assert_exact_prefix, compare, revise
from test_allowance_pace_layout import point, prepared, write
from test_allowance_window_cache import AT, add_event, breakdown_home


@pytest.mark.parametrize("operation", ["insert", "update"])
def test_displaced_live_association_changes_historical_conflict(tmp_path, operation):
    path = tmp_path / "ledger.sqlite3"
    write(path, (point(0, used=10), point(2, used=55),
                 point(2, used=5, slot="secondary"), point(3, used=60)))
    previous = write(path, (point(1, used=50),), source="old", provenance="live")
    old = prepared(path, reuse=True)
    write(path, (point(60, used=65),), source="recent")
    with open_ledger(path) as writer:
        writer.execute("pragma recursive_triggers=off")
        victim = writer.execute("select rowid from quota_provenance where source_key='old'").fetchone()[0]
        if operation == "insert":
            writer.execute("""insert or replace into quota_provenance(rowid,observation_key,source_key,provenance)
                select ?, observation_key, 'fresh', 'live' from quota_provenance where source_key='recent'""", (victim,))
        else:
            writer.execute("""update or replace quota_provenance set rowid=?, provenance='live'
                where source_key='recent'""", (victim,))
        writer.commit()
        assert not prefix_unchanged(writer, previous, token(writer), point(3).timestamp_seconds)
    # Removing the live floor reveals the conflicting five-percent task sample.
    expected = prepared(path, reuse=False)
    series = ("codex", 10080)
    assert old.series[series].checkpoints[2][2] == 0
    assert expected.series[series].checkpoints[2][2] == 1
    assert prepared(path, reuse=True) == expected


def test_replacement_can_displace_an_earlier_observation_key(tmp_path):
    path = tmp_path / "ledger.sqlite3"
    previous = write(path, (point(0), point(1)))
    prepared(path, reuse=True)
    with open_ledger(path) as writer:
        writer.execute("pragma recursive_triggers=off")
        writer.execute("""insert or replace into quota_observations
            select observation_key, ?, ?, 1, limit_id, slot, plan, used_percent,
                   duration_minutes, resets_at, reset_credits, null
            from quota_observations where timestamp=?""",
            (point(9).timestamp, point(9).timestamp, point(0).timestamp))
        writer.commit()
        assert not prefix_unchanged(writer, previous, token(writer), point(1).timestamp_seconds)
    assert prepared(path, reuse=True) == prepared(path, reuse=False)


@pytest.mark.parametrize("key", ["event_id", "source_record", "update"])
def test_implicit_usage_delete_discards_ordered_costs_and_fits(tmp_path, key):
    path = breakdown_home(tmp_path, projects=2, days=8, extended=True)
    compare(path)
    stamp = AT + timedelta(hours=9)
    with open_ledger(path) as writer:
        writer.execute("pragma recursive_triggers=off")
        assert writer.execute("pragma foreign_keys").fetchone()[0]
        event = dict(writer.execute("""select e.* from ledger_usage_events e
            join ledger_generations g using(generation_id) where g.status='trusted'
            order by e.timestamp_us limit 1""").fetchone())
        event.update(timestamp=stamp.isoformat(), timestamp_us=int(stamp.timestamp()) * 1_000_000)
        if key == "event_id":
            event["source_record_index"] += 1_000_000
        elif key == "source_record":
            event["event_id"] = None
        else:
            add_event(writer, stamp + timedelta(minutes=1))
            writer.execute("""update or replace ledger_usage_events set generation_id=?,source_record_index=?
                where event_id=(select max(event_id) from ledger_usage_events)""",
                (event["generation_id"], event["source_record_index"]))
        if key != "update":
            writer.execute(f"""insert or replace into ledger_usage_events ({','.join(event)})
                values ({','.join(':'+field for field in event)})""", event)
        increment_ledger_revision(writer)
        writer.commit()
    assert compare(path, trust_prices=False)[0] == [None]
    assert_exact_prefix(path)
    revise(path)
    assert compare(path) == ([], [])


@pytest.mark.parametrize("bound", ["start", "end"])
def test_invalid_dirty_bound_falls_back_once(tmp_path, bound):
    path = breakdown_home(tmp_path, projects=2, days=8, extended=True)
    compare(path)
    with open_ledger(path) as writer:
        add_event(writer, AT + timedelta(hours=1))
        writer.execute(f"update allowance_window_dirty set {bound}='damaged' where kind='usage'")
        increment_ledger_revision(writer)
        writer.commit()
    assert compare(path, trust_prices=False)[0] == [None]
    assert_exact_prefix(path)
    revise(path)
    assert compare(path) == ([], [])


@pytest.mark.parametrize("first_repair", ["eager", "deferred"])
def test_repair_does_not_reauthorize_other_modes_themes_or_pages(tmp_path, first_repair):
    path = breakdown_home(tmp_path, projects=2, days=8, extended=True)

    def render(mode):
        return render_ledger_report(tmp_path, range_name="all" if mode == "eager" else "today",
            project_keys=[], theme="night" if mode == "eager" else "auto", timezone_name="UTC",
            now=AT, allowance_history=mode)

    expected = {mode: render(mode) for mode in ("deferred", "eager")}
    with open_ledger(path) as writer:
        writer.execute("delete from allowance_report_cache where pricing_revision like '%:pace-state'")
        writer.execute("update allowance_report_cache set report_json='damaged'")
        writer.execute("""update rendered_reports set html='damaged' where
            cache_key glob 'allowance-page:*' or cache_key glob 'allowance-html:*'
            or html like '%<!DOCTYPE html>%'""")
        writer.commit()
    for mode in (first_repair, "eager", "deferred", "eager"):
        actual = render(mode)
        assert actual.html == expected[mode].html
        assert actual.allowance_navigation == expected[mode].allowance_navigation
