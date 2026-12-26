"""Human reset periods reconcile against usage, not raw fit fragments."""
from dataclasses import replace
from datetime import UTC, datetime, timedelta
from copy import deepcopy

import pytest

from codex_usage.allowance_cost_pace import CostPrefix
from codex_usage.allowance_display_history import display_history
from codex_usage.allowance_models import QuotaObservation
from codex_usage.allowance_report_codec import decode_report, encode_report
from codex_usage.allowance_reset_economics import reset_history

AT = datetime(2026, 10, 1, tzinfo=UTC)


def point(hour, used, deadline=6, **kwargs):
    return replace(QuotaObservation((AT+timedelta(hours=hour)).isoformat(), "codex", "primary", "pro",
        used, 10080, int((AT+timedelta(hours=deadline)).timestamp()), 2), **kwargs)


def prefix(events):
    times, costs, unknown = [], [0.], [0]
    for hour, cost, unpriced in events:
        times.append(AT.timestamp()+hour*3600)
        costs.append(costs[-1]+cost)
        unknown.append(unknown[-1]+unpriced)
    return CostPrefix(times, costs, unknown)


def build(live, tasks=(), events=(), windows=(), *, complete=True):
    points = list(live)+list(tasks)
    provenance = {p: {"Live probe" if p in live else "Task snapshot"} for p in points}
    history = display_history(points, provenance, windows, [live[-1]], live_points=set(live))
    return history, reset_history(history, set(live), [live[-1]], windows, prefix(events), coverage_complete=complete)


def test_plan_change_is_not_reported_as_an_actual_reset():
    live = [point(0, 20), point(1, 30, plan="plus"), point(2, 40, plan="plus")]
    raw, history = build(live, events=[(0, 10, 0), (1, 20, 0), (2, 30, 0)])
    current, previous = history["periods"]
    assert current["reset_opening"] is None and previous["reset_closure"] is None
    assert current["identity_opening"]["kind"] == "plan change"
    assert previous["identity_closure"]["kind"] == "plan change"
    assert [p["usage_usd"] for p in history["periods"]] == [50, 10]
    report = dict(display_history=raw, reset_history=history, windows=[], qualified=[], history=[], headline=None)
    assert decode_report(encode_report(report)) == report


def test_period_value_selects_one_contained_fit_never_sums_or_averages():
    live = [point(0, 80), point(1, 0, 8), point(2, 20, 8), point(3, 40, 8)]
    def window(points, value, span, priced=True):
        return dict(points=[dict(p.to_dict(), provenance="Live probe") for p in points],
            limit_id="codex", duration_minutes=10080, plan="pro", start=points[0].timestamp, end=points[-1].timestamp,
            estimate=dict(value=value, confidence="Low/provisional", span=span), fully_priced=priced)
    windows = [window(live[1:], 50, 40), window(live[2:], 500, 20), window(live, 999, 80),
               window(live[1:], 900, 60, priced=False)]
    raw, history = build(live, windows=windows)
    current = history["periods"][0]
    assert current["allowance_value"] == 50 and current["allowance_fit_index"] == 0
    report = dict(display_history=raw, reset_history=history, windows=windows, qualified=[], history=[], headline=None)
    restored = decode_report(encode_report(report))
    assert restored == report
    assert restored["reset_history"]["captures"] is restored["display_history"]["captures"]


def test_valid_pre_full_fit_is_retained_when_raw_window_has_a_credit_tail(tmp_path):
    from release_tooling_support import load_tool
    report = load_tool("allowance_period_fixture").reset_economics_fixture(tmp_path)
    original = report["reset_history"]["periods"][0]["allowance_value"]
    current = [point(0, i*10) for i in range(6)]
    current = [replace(p, timestamp=(AT+timedelta(hours=i)).isoformat()) for i, p in enumerate(current)]
    current += [point(6, 100), point(7, 100)]
    window = dict(points=[dict(p.to_dict(), provenance="Live probe") for p in current],
        limit_id="codex", duration_minutes=10080, plan="pro", start=current[0].timestamp,
        end=current[-1].timestamp, fit_end=current[5].timestamp,
        estimate=dict(value=original, confidence="Low/provisional", span=50), fully_priced=True)
    _, history = build(current, windows=[window])
    assert original is not None and history["periods"][0]["allowance_value"] == original


@pytest.mark.parametrize("damage", [{"usage_usd": float("nan")}, {"allowance_used": 120},
    {"usage_usd_min": 1e30}, {"unpriced_tokens": True}, {"allowance_value": 999}])
def test_reset_codec_rejects_invalid_summary_totals(damage):
    raw, history = build([point(0, 20), point(1, 30)], events=[(1, 5, 0)])
    history = deepcopy(history)
    history["periods"][0].update(damage)
    with pytest.raises(ValueError, match="reset|Reset"):
        encode_report(dict(display_history=raw, reset_history=history,
                           windows=[], history=[], qualified=[], headline=None))
