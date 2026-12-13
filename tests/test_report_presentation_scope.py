"""Collector clock boundaries used by the native panel's retained view."""
from datetime import UTC, datetime
from zoneinfo import ZoneInfo

import pytest

from codex_usage.report_presentation_scope import presentation_scope


@pytest.mark.parametrize(("day", "hours"), ((datetime(2026, 3, 8, 12, tzinfo=UTC), 23),
                                         (datetime(2026, 11, 1, 12, tzinfo=UTC), 25)))
def test_presentation_scope_uses_the_actual_local_day(day, hours):
    scope = presentation_scope(day, ZoneInfo("America/Toronto"), False, "test-ledger")
    assert scope["day_start"] < day.timestamp() < scope["day_end"]
    assert scope["day_end"] - scope["day_start"] == hours * 3600
    assert scope["ledger_instance"] == "test-ledger"
    assert scope["auto_transitions"] is False
