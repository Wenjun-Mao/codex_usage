from datetime import UTC, datetime
from pathlib import Path


from codex_usage import pricing
from codex_usage.aggregation import (
    summarize_records,
)
from codex_usage.models import ROOT_USAGE_ROLE, TokenUsage, UsageRecord
from codex_usage.pricing import EffectiveModelRate, ModelRate


def test_aggregation_prices_records_with_rates_effective_at_each_timestamp(
    monkeypatch, tmp_path: Path
) -> None:
    monkeypatch.setattr(
        pricing,
        "API_PRICING_USD_SCHEDULE",
        (
            EffectiveModelRate(
                model_key="gpt-test-effective",
                effective_from=datetime(1970, 1, 1, tzinfo=UTC),
                rate=ModelRate(
                    input_per_1m=1.0,
                    cached_input_per_1m=0.1,
                    output_per_1m=10.0,
                ),
            ),
            EffectiveModelRate(
                model_key="gpt-test-effective",
                effective_from=datetime(2026, 8, 18, tzinfo=UTC),
                rate=ModelRate(
                    input_per_1m=2.0,
                    cached_input_per_1m=0.2,
                    output_per_1m=20.0,
                ),
            ),
        ),
    )
    records = [
        UsageRecord(
            timestamp=datetime(2026, 8, 17, 12, tzinfo=UTC),
            usage=TokenUsage(
                input_tokens=1_000_000,
                output_tokens=100_000,
                total_tokens=1_100_000,
            ),
            session_id="before",
            file_path=tmp_path / "before.jsonl",
            usage_role=ROOT_USAGE_ROLE,
            model="gpt-test-effective",
        ),
        UsageRecord(
            timestamp=datetime(2026, 8, 18, 12, tzinfo=UTC),
            usage=TokenUsage(
                input_tokens=1_000_000,
                output_tokens=100_000,
                total_tokens=1_100_000,
            ),
            session_id="after",
            file_path=tmp_path / "after.jsonl",
            usage_role=ROOT_USAGE_ROLE,
            model="gpt-test-effective",
        ),
    ]

    total = summarize_records(records)

    assert total.cost.total_usd == 6.0
    assert total.cost.unpriced_tokens == 0
