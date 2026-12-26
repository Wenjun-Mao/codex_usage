from datetime import UTC, datetime


import codex_usage.pricing as pricing
from codex_usage.pricing import (
    EffectiveModelRate,
    ModelRate,
    rate_for_model,
)


def test_rate_lookup_requires_exact_model_or_explicit_alias(monkeypatch) -> None:
    base_rate = ModelRate(input_per_1m=1.0, cached_input_per_1m=0.1, output_per_1m=2.0)
    schedule = (
        EffectiveModelRate(
            model_key="gpt-5.6",
            effective_from=datetime(1970, 1, 1, tzinfo=UTC),
            rate=base_rate,
            aliases=("gpt-5.6-2026-08-18",),
        ),
    )
    monkeypatch.setattr(pricing, "API_PRICING_USD_SCHEDULE", schedule)

    assert rate_for_model("gpt-5.6") == base_rate
    assert rate_for_model("GPT-5.6") == base_rate
    assert rate_for_model("gpt-5.6-2026-08-18") == base_rate
    assert rate_for_model("gpt-5.6-pro") is None
    assert rate_for_model("gpt-5.6-mini") is None
    assert rate_for_model("wrapper-gpt-5.6") is None


def test_effective_dated_rate_lookup_uses_latest_rate_when_at_is_omitted(monkeypatch) -> None:
    monkeypatch.setattr(
        pricing,
        "API_PRICING_USD_SCHEDULE",
        (
            EffectiveModelRate(
                model_key="example-model",
                effective_from=datetime(1970, 1, 1, tzinfo=UTC),
                rate=ModelRate(input_per_1m=1.0, cached_input_per_1m=0.1, output_per_1m=10.0),
            ),
            EffectiveModelRate(
                model_key="example-model",
                effective_from=datetime(2026, 8, 18, tzinfo=UTC),
                rate=ModelRate(input_per_1m=2.0, cached_input_per_1m=0.2, output_per_1m=20.0),
            ),
        ),
    )

    assert rate_for_model("example-model").input_per_1m == 2.0


def test_effective_dated_rate_lookup_uses_record_timestamp(monkeypatch) -> None:
    monkeypatch.setattr(
        pricing,
        "API_PRICING_USD_SCHEDULE",
        (
            EffectiveModelRate(
                model_key="example-model",
                effective_from=datetime(1970, 1, 1, tzinfo=UTC),
                rate=ModelRate(input_per_1m=1.0, cached_input_per_1m=0.1, output_per_1m=10.0),
            ),
            EffectiveModelRate(
                model_key="example-model",
                effective_from=datetime(2026, 8, 18, tzinfo=UTC),
                rate=ModelRate(input_per_1m=2.0, cached_input_per_1m=0.2, output_per_1m=20.0),
            ),
        ),
    )

    before = rate_for_model("example-model", at=datetime(2026, 8, 17, 23, 59, 59, tzinfo=UTC))
    after = rate_for_model("example-model", at=datetime(2026, 8, 18, tzinfo=UTC))

    assert before is not None
    assert before.input_per_1m == 1.0
    assert after is not None
    assert after.input_per_1m == 2.0


def test_effective_dated_rate_lookup_is_independent_of_schedule_order(
    monkeypatch,
) -> None:
    older = EffectiveModelRate(
        model_key="example-model",
        effective_from=datetime(1970, 1, 1, tzinfo=UTC),
        rate=ModelRate(
            input_per_1m=1.0,
            cached_input_per_1m=0.1,
            output_per_1m=10.0,
        ),
        aliases=("example-alias",),
    )
    newer = EffectiveModelRate(
        model_key="example-model",
        effective_from=datetime(2026, 8, 18, tzinfo=UTC),
        rate=ModelRate(
            input_per_1m=2.0,
            cached_input_per_1m=0.2,
            output_per_1m=20.0,
        ),
        aliases=("example-alias",),
    )
    monkeypatch.setattr(pricing, "API_PRICING_USD_SCHEDULE", (newer, older))

    assert rate_for_model(
        "example-alias",
        at=datetime(2026, 8, 17, tzinfo=UTC),
    ) == older.rate
    assert rate_for_model("example-model") == newer.rate
