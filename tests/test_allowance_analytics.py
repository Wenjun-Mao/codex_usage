from dataclasses import replace
from datetime import UTC, datetime, timedelta

import pytest

from codex_usage.allowance_estimation import estimate_window
from codex_usage.allowance_models import QuotaObservation
from codex_usage.allowance_windows import AllowanceWindow, segment_windows


BASE = datetime(2026, 9, 1, tzinfo=UTC)


def point(index, used, **kwargs):
    return QuotaObservation((BASE + timedelta(hours=index)).isoformat(), "codex", "primary", "pro", used, 333,
                            int((BASE + timedelta(hours=20)).timestamp()), **kwargs)


@pytest.mark.parametrize("completed,span,bins,priced,coverage,expected", [
    (True, 60, 13, True, True, "High"),
    (True, 30, 7, True, True, "Medium"),
    (True, 12, 5, True, True, "Low/provisional"),
    (False, 60, 13, True, True, "Low/provisional"),
    (True, 60, 13, False, True, "Low/provisional"),
    (True, 60, 13, True, False, "Low/provisional"),
    (True, 9, 10, True, True, "insufficient"),
    (True, 50, 4, True, True, "insufficient"),
])
def test_confidence_gates_and_independent_slope_oracle(completed, span, bins, priced, coverage, expected):
    points = [point(i, round(i * span / (bins - 1))) for i in range(bins)]
    window = AllowanceWindow(points, "scheduled-compatible" if completed else "ongoing")
    # A nonzero intercept must have no effect on the expected $1,200 slope.
    estimate = estimate_window(window, [321 + 12 * p.used_percent for p in points],
                               fully_priced=priced, coverage_complete=coverage)
    assert estimate.confidence == expected
    if priced and expected != "insufficient":
        assert estimate.value == pytest.approx(1200)
        assert estimate.r_squared == pytest.approx(1)
    else:
        assert estimate.value is None


def test_noisy_or_inconsistent_fit_does_not_qualify():
    points = [point(i, i * 5) for i in range(13)]
    window = AllowanceWindow(points, "scheduled-compatible")
    noisy = [i * i * 10 for i in range(13)]
    estimate = estimate_window(window, noisy, fully_priced=True)
    assert estimate.confidence == "Low/provisional"
    assert estimate.sensitivity_ratio > 1.35
    assert estimate_window(window, list(reversed(noisy)), fully_priced=True).value is None


def test_same_timestamp_unknown_metadata_does_not_hide_conflict():
    points = [point(0, 20), replace(point(0, 70), plan=""), point(1, 80)]
    windows = segment_windows(points)
    assert len(windows) == 1 and windows[0].ambiguous
    assert windows[0].points == [points[0], points[2]]
    changed = segment_windows([point(0, 20), replace(point(0, 20), plan="plus"), point(1, 30)])
    assert [w.identity_plan for w in changed] == ["pro", "plus", "pro"]
