from datetime import UTC, datetime
from pathlib import Path

import pytest

from codex_usage.model_presentation import model_display_sort_key
from codex_usage.models import TokenUsage, UsageRecord
from codex_usage.report_breakdown import OTHER_MODEL_KEY, build_report_breakdown
from codex_usage.report_breakdown_view import build_breakdown_view

LAUNCH = datetime(2026, 10, 26, tzinfo=UTC)
MODEL = "gpt-6.1-terra"


def record(index, *, model=MODEL, timestamp=LAUNCH):
    return UsageRecord(timestamp=timestamp,
        usage=TokenUsage(input_tokens=1000, output_tokens=100, total_tokens=1100),
        session_id=f"session-{index}", file_path=Path("/tmp/synthetic.jsonl"),
        usage_role="root", model=model)


def test_terra_sort_and_eight_model_breakdown_preserve_colors_and_all_totals():
    models = (MODEL, "gpt-6.1-sol", "gpt-6-astra", "gpt-6-sol", "gpt-6-luna",
              "gpt-5.6-sol", "gpt-5.6-terra", "gpt-5.6-luna")
    assert sorted(models[:3], key=model_display_sort_key) == ["gpt-6.1-sol", MODEL, "gpt-6-astra"]
    records = [record(index, model=model) for index, model in enumerate(models)]
    breakdown = build_report_breakdown(records)
    view = build_breakdown_view(breakdown)
    assert len(breakdown.model_rows) == 8
    assert len(view.model_legend) == 8
    assert view.model_legend[-1].key == OTHER_MODEL_KEY
    assert view.model_legend[-1].color_slot == 7
    assert len({item.color_slot for item in view.model_legend}) == 8
    assert sum(point.total_tokens for point in view.model_points) == 8800
    assert sum(point.cost_usd for point in view.model_points) == pytest.approx(
        sum(row.cost.total_usd for row in breakdown.model_rows))
    slots = {item.key: item.color_slot for item in view.model_legend}
    for model, expected in (("gpt-6.1-sol", 6), ("gpt-6-astra", 0), ("gpt-6-sol", 4),
                            ("gpt-6-luna", 5), ("gpt-5.6-sol", 1), ("gpt-5.6-terra", 2)):
        if model in slots:
            assert slots[model] == expected
