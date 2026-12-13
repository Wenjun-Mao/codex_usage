"""Legacy report caches and unverified hot receipts cannot certify allowance fits."""
from dataclasses import replace
from datetime import timedelta
import json
from unittest.mock import patch

import pytest

from codex_usage import allowance_index, allowance_queries, allowance_usage_continuity
from codex_usage.agent_reports import PRICING_REVISION, render_ledger_report
from codex_usage.allowance_store import store_observations
from codex_usage.ledger_schema import increment_ledger_revision, ledger_revision, open_ledger
from test_allowance_window_cache import AT, add_event, breakdown_home, point


def allowance(path):
    with open_ledger(path, read_only=True) as reader:
        reader.execute("begin")
        status = allowance_queries.allowance_status(reader, now=AT)
        actual = allowance_index.indexed_allowance_report(reader, path, revision=ledger_revision(reader),
            pricing_revision=PRICING_REVISION, coverage_complete=True, status=status)
        return actual, allowance_queries.build_allowance_report(reader, status=status)


def test_first_upgrade_refits_markerless_closed_windows_without_repricing_history(tmp_path):
    path = breakdown_home(tmp_path, projects=2, days=12)
    samples = [replace(point(AT - timedelta(days=10 - i), used=10 + i*11),
                       resets_at=int((AT - timedelta(days=3)).timestamp())) for i in range(7)]
    with open_ledger(path) as writer:
        writer.execute("""update ledger_usage_events set model_id=(
            select model_id from ledger_models where model_key='gpt-6.1-sol')""")
        store_observations(writer, samples, source_key="closed-window", provenance="parsed")
        writer.commit()
    # Seed the pre-upgrade namespaces and underlying prices. Discard the receipt
    # installed by the current writer so this has only legacy authority.
    with patch.object(allowance_index, "ALLOWANCE_REPORT_REVISION", 12):
        legacy, expected = allowance(path)
        _, legacy_revision = allowance_index._revisions(PRICING_REVISION)
    assert legacy == expected
    continuity = allowance_usage_continuity
    with open_ledger(path) as writer:
        for trigger in continuity.definitions():
            writer.execute(f"drop trigger {trigger}")
        writer.execute(f"drop table {continuity.TABLE}")
        writer.execute("delete from ledger_meta where key=?", (continuity.INSTALLED_KEY,))
        writer.execute("update allowance_report_cache set report_json=? where pricing_revision=?",
                       (json.dumps({"paces": legacy["paces"]}), legacy_revision + ":pace-state"))
        changed = writer.execute("""select event_id from ledger_usage_events
            where timestamp like '2026-09-30%' and input_tokens > 0 order by timestamp_us limit 1""").fetchone()[0]
        writer.execute("""update ledger_usage_events set input_tokens=input_tokens+1000000000,
            total_tokens=total_tokens+1000000000 where event_id=?""", (changed,))
        writer.execute("delete from allowance_window_dirty where kind='usage'")
        add_event(writer, AT + timedelta(hours=12))
        increment_ledger_revision(writer)
        writer.commit()

    with patch.object(allowance_index, "estimate_cost", wraps=allowance_index.estimate_cost) as price:
        repaired, expected = allowance(path)
    assert repaired == expected
    assert any(old["completed"] and old["estimate"] != new["estimate"]
               for old, new in zip(legacy["windows"], repaired["windows"], strict=True))
    assert price.call_count == 2


def test_missing_current_pace_receipt_fences_hot_report_and_html_without_price_rewrite(tmp_path):
    path = breakdown_home(tmp_path, projects=2, days=12, extended=True)
    options = dict(range_name="all", project_keys=[], theme="night", timezone_name="UTC", now=AT)
    first = render_ledger_report(tmp_path, **options)
    prefix = "legacy HTML should never reach the dashboard"
    with open_ledger(path) as writer:
        writer.execute("update allowance_report_cache set report_json=? where pricing_revision like '%:pace-state'",
                       (json.dumps({"paces": []}),))
        writer.execute("update rendered_reports set html=?||html where html like '%<!DOCTYPE html>%'", (prefix,))
        writer.commit()
    with open_ledger(path, read_only=True) as reader:
        assert allowance_index.cached_allowance_pace(reader, revision=first.ledger_revision,
            pricing_revision=PRICING_REVISION, coverage_complete=first.status.coverage.complete) is None
    with patch.object(allowance_index, "_decode_cached_report",
                      side_effect=AssertionError("Read a report without its publication receipt")):
        with patch.object(allowance_index, "estimate_cost",
                          side_effect=AssertionError("Repriced unchanged usage on a markerless no-op")):
            repaired = render_ledger_report(tmp_path, **options)
    assert prefix not in repaired.html
    assert repaired.html == first.html
    assert render_ledger_report(tmp_path, **options).html == first.html


@pytest.mark.parametrize("change", [
    "legacy-report", "unknown-codec", "markerless", "coverage", "revision", "pricing", "dirty-usage", "conflict",
])
def test_prior_codec_cannot_authorize_html_outside_verified_publication(tmp_path, change):
    path = breakdown_home(tmp_path, projects=1, days=4, extended=True)
    with patch.object(allowance_index, "REPORT_CACHE_FORMAT_REVISION", 2):
        actual, expected = allowance(path)
        _, old_key = allowance_index._revisions(PRICING_REVISION)
    assert actual == expected
    old_key += ":pace-state"
    with open_ledger(path) as writer:
        revision = ledger_revision(writer)
        args = dict(revision=revision, pricing_revision=PRICING_REVISION, coverage_complete=True)
        assert allowance_index.compatible_allowance_html(writer, **args)
        if change == "legacy-report":
            writer.execute("update allowance_report_cache set pricing_revision=? where pricing_revision=?",
                           (old_key.replace(f":report-{allowance_index.ALLOWANCE_REPORT_REVISION}:", ":report-12:"), old_key))
        elif change == "unknown-codec":
            writer.execute("update allowance_report_cache set pricing_revision=? where pricing_revision=?",
                           (old_key.replace("cache-format-2:", "cache-format-99:"), old_key))
        elif change == "markerless":
            writer.execute("update allowance_report_cache set report_json=? where pricing_revision=?",
                           (json.dumps({"paces": actual["paces"]}), old_key))
        elif change == "coverage":
            args["coverage_complete"] = False
        elif change == "revision":
            args["revision"] += 1
        elif change == "pricing":
            args["pricing_revision"] = "another-pricing-contract"
        elif change == "dirty-usage":
            add_event(writer, AT + timedelta(hours=12))
        elif change == "conflict":
            _, current_key = allowance_index._revisions(PRICING_REVISION)
            writer.execute("insert into allowance_report_cache values (?,?,?,?)",
                           (revision, current_key + ":pace-state", 1, json.dumps({"paces": []})))
        assert not allowance_index.compatible_allowance_html(writer, **args)
