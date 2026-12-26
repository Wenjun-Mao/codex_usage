"""Forecast continuity is deliberately stronger than retrospective dollar history."""
from dataclasses import replace
from datetime import UTC, datetime, timedelta


from codex_usage.allowance_models import QuotaObservation
from codex_usage.allowance_pace import fit_paces as fit_prepared, pace_state
from codex_usage.allowance_pace_evidence import prepare_pace_evidence


def fit_paces(points, anchor, live_points):
    return fit_prepared(prepare_pace_evidence(points, live_points), anchor)


BASE = datetime(2026, 9, 30, 12, tzinfo=UTC)
RESET = int((BASE + timedelta(days=2)).timestamp())


def point(hour, used, **kw):
    return replace(QuotaObservation((BASE + timedelta(hours=hour)).isoformat(),
                                   "codex", "primary", "pro", used, 10080, RESET, 3), **kw)


def fit(points):
    return fit_paces(points, points[-1], set(points))


def test_future_metadata_cannot_change_plan_resolution_or_membership():
    points = [point(0, 10), point(.5, 12, plan=""), point(1, 14, plan="")]
    before = fit(points)
    assert fit_paces(points + [point(2, 16, plan="plus")], points[-1], set(points)) == before
    assert before[0]["rate"] == 4
    assert fit_paces(points, points[-1], set())[0]["rate"] is None
    assert fit([points[0], replace(points[1], slot="secondary"), points[2]]) == before
    assert fit_paces(points + [point(.25, 90, limit_id="other")], points[-1], set(points)) == before


def test_actual_endpoints_gates_and_missing_live_reset():
    points = [point(0, 10), point(.25, 11), point(.5, 12)]
    assert fit(points)[0]["rate"] == 4
    assert fit([points[0], points[-1]])[0]["reason"] == "too few observations"
    assert fit([point(0, 10), point(.1, 11), point(.2, 12)])[0]["reason"] == "short observed span"
    assert fit([point(0, 10), point(.1, 11), point(1, 14)])[0]["reason"] == "observation gap"
    missing = points[:-1] + [replace(points[-1], resets_at=None)]
    pace = fit(missing)[0]
    assert pace["rate"] == 4 and pace["reset_balance"] is None
    assert pace_state(pace, "fresh", pace["anchor"]) == "missing reset"
