from datetime import UTC, datetime, timedelta
from pathlib import Path

import pytest

from codex_usage.aggregation import aggregate_records
from codex_usage.models import TokenUsage, UsageRecord
from codex_usage.pricing import (
    ModelRate,
    credit_rate_for_model,
    estimate_codex_credits,
    estimate_cost,
    rate_for_model,
)

ASTRA = "gpt-6.3-astra"
LAUNCH = datetime(2026, 12, 11, tzinfo=UTC)


def test_astra_launch_and_exact_model_matching():
    assert rate_for_model(" GPT-6.3-ASTRA ", LAUNCH) == ModelRate(8, .4, 40, 10)
    assert credit_rate_for_model(ASTRA, LAUNCH) == ModelRate(200, 10, 1000)
    for model in ("gpt-6.3", "gpt-6.3-sol", f"{ASTRA}-fast", f"{ASTRA}-2026-12-11"):
        assert rate_for_model(model) is None
        assert credit_rate_for_model(model) is None


@pytest.mark.parametrize("inputs, rates", [
    (272_000, (8, .4, 10, 40)),
    (272_001, (16, .8, 20, 60)),
])
def test_astra_whole_request_api_tier_and_flat_standard_credits(inputs, rates):
    usage = TokenUsage(input_tokens=inputs, cached_input_tokens=200_000,
                       cache_write_input_tokens=50_000, output_tokens=10_000,
                       reasoning_output_tokens=5_000, total_tokens=inputs + 10_000)
    cost = estimate_cost(usage, ASTRA, LAUNCH)
    ordinary, cached, write, output = rates
    expected = ((inputs - 250_000) / 1e6 * ordinary, .2 * cached, .05 * write, .01 * output)
    assert (cost.ordinary_input_usd, cost.cached_input_usd, cost.cache_write_input_usd,
            cost.output_usd) == pytest.approx(expected)
    assert cost.total_usd == pytest.approx(sum(expected))
    credits = estimate_codex_credits(usage, ASTRA, LAUNCH)
    assert credits.total_credits == pytest.approx((inputs - 200_000) / 1e6 * 200 + .2 * 10 + .01 * 1000)


def test_astra_usage_stays_separate_and_prelaunch_events_remain_unpriced():
    before = LAUNCH - timedelta(microseconds=1)
    usage = TokenUsage(input_tokens=1_000, output_tokens=100, total_tokens=1_100)
    events = ((ASTRA, before), (ASTRA, LAUNCH), ("gpt-6.2-astra", before))
    rows = aggregate_records([
        UsageRecord(timestamp=at, usage=usage, session_id=str(index),
                    file_path=Path("/tmp/synthetic.jsonl"), usage_role="root", model=model)
        for index, (model, at) in enumerate(events)
    ], "model", UTC)
    assert {row.key: row.usage.total_tokens for row in rows} == {ASTRA: 2200, "gpt-6.2-astra": 1100}
    for row in rows:
        assert (row.cost.total_usd, row.credits.total_credits) == pytest.approx((.012, .3))
        assert row.cost.unpriced_tokens == row.credits.unpriced_tokens == (1100 if row.key == ASTRA else 0)
