from __future__ import annotations

from datetime import UTC, datetime

from codex_usage.bedrock_pricing import (
    BEDROCK_API_RATE_ROWS,
)
from codex_usage.models import TokenUsage
from codex_usage.pricing_breakdowns import CostBreakdown, CreditBreakdown
from codex_usage.pricing_models import (
    LARGE_CONTEXT_API_PRICING,
    STANDARD_REQUEST_PRICING,
    ModelRate as ModelRate,
    RequestLevelLongContextPricing as RequestLevelLongContextPricing,
    RequestPricingContract as RequestPricingContract,
)
from codex_usage.subscription_usage import AUTO_REVIEW_FREE_FROM, AUTO_REVIEW_MODEL
from codex_usage.pricing_schedule import (
    EffectiveModelRate as EffectiveModelRate,
    schedule_entry_for_model as _schedule_entry_for_model,
)


PRICING_AS_OF = "2026-12-11"
PRICING_METHOD = "effective_dated"
BASELINE_EFFECTIVE_FROM = datetime(1970, 1, 1, tzinfo=UTC)
GPT_5_6_API_EFFECTIVE_FROM = datetime(2026, 6, 26, tzinfo=UTC)
GPT_5_6_CREDIT_EFFECTIVE_FROM = datetime(2026, 7, 9, tzinfo=UTC)
GPT_5_6_TERRA_LUNA_API_REDUCTION_EFFECTIVE_FROM = datetime(
    2026,
    7,
    31,
    tzinfo=UTC,
)
GPT_5_6_SOL_API_REDUCTION_EFFECTIVE_FROM = datetime(
    2026,
    8,
    22,
    tzinfo=UTC,
)
GPT_6_ASTRA_PRICING_EFFECTIVE_FROM = datetime(2026, 9, 4, tzinfo=UTC)
GPT_6_SOL_LUNA_API_EFFECTIVE_FROM = datetime(2026, 9, 22, tzinfo=UTC)
GPT_6_1_SOL_PRICING_EFFECTIVE_FROM = datetime(2026, 9, 29, tzinfo=UTC)
GPT_6_1_TERRA_PRICING_EFFECTIVE_FROM = datetime(2026, 10, 26, tzinfo=UTC)
GPT_6_2_PRICING_EFFECTIVE_FROM = datetime(2026, 11, 17, tzinfo=UTC)
GPT_6_3_ASTRA_PRICING_EFFECTIVE_FROM = datetime(2026, 12, 11, tzinfo=UTC)
GPT_5_6_CURRENT_CREDIT_EFFECTIVE_FROM = datetime(2026, 9, 4, tzinfo=UTC)


def _effective_rate(
    model_key: str,
    *,
    input_per_1m: float,
    cached_input_per_1m: float,
    output_per_1m: float,
    cache_write_input_per_1m: float | None = None,
    effective_from: datetime = BASELINE_EFFECTIVE_FROM,
    aliases: tuple[str, ...] = (),
    request_pricing_contract: RequestPricingContract = STANDARD_REQUEST_PRICING,
) -> EffectiveModelRate:
    return EffectiveModelRate(
        model_key=model_key,
        effective_from=effective_from,
        rate=ModelRate(
            input_per_1m=input_per_1m,
            cached_input_per_1m=cached_input_per_1m,
            output_per_1m=output_per_1m,
            cache_write_input_per_1m=cache_write_input_per_1m,
        ),
        aliases=aliases,
        request_pricing_contract=request_pricing_contract,
    )


API_PRICING_USD_SCHEDULE: tuple[EffectiveModelRate, ...] = tuple(
    _effective_rate(
        row.model_key,
        input_per_1m=row.input_per_1m,
        cached_input_per_1m=row.cached_input_per_1m,
        output_per_1m=row.output_per_1m,
        cache_write_input_per_1m=row.cache_write_input_per_1m,
        effective_from=row.effective_from,
        aliases=row.aliases,
        request_pricing_contract=LARGE_CONTEXT_API_PRICING,
    )
    for row in BEDROCK_API_RATE_ROWS
) + (
    _effective_rate(
        "gpt-6.3-astra",
        input_per_1m=8.00,
        cached_input_per_1m=0.40,
        output_per_1m=40.00,
        cache_write_input_per_1m=10.00,
        effective_from=GPT_6_3_ASTRA_PRICING_EFFECTIVE_FROM,
        request_pricing_contract=LARGE_CONTEXT_API_PRICING,
    ),
    _effective_rate(
        "gpt-6.2-astra",
        input_per_1m=8.00,
        cached_input_per_1m=0.40,
        output_per_1m=40.00,
        cache_write_input_per_1m=10.00,
        effective_from=GPT_6_2_PRICING_EFFECTIVE_FROM,
        request_pricing_contract=LARGE_CONTEXT_API_PRICING,
    ),
    _effective_rate(
        "gpt-6.2-sol",
        input_per_1m=2.00,
        cached_input_per_1m=0.10,
        output_per_1m=10.00,
        cache_write_input_per_1m=2.50,
        effective_from=GPT_6_2_PRICING_EFFECTIVE_FROM,
        request_pricing_contract=LARGE_CONTEXT_API_PRICING,
    ),
    _effective_rate(
        "gpt-6.1-terra",
        input_per_1m=1.00,
        cached_input_per_1m=0.05,
        output_per_1m=5.00,
        cache_write_input_per_1m=1.25,
        effective_from=GPT_6_1_TERRA_PRICING_EFFECTIVE_FROM,
        request_pricing_contract=LARGE_CONTEXT_API_PRICING,
    ),
    _effective_rate(
        "gpt-6.1-sol",
        input_per_1m=2.00,
        cached_input_per_1m=0.10,
        output_per_1m=10.00,
        cache_write_input_per_1m=2.50,
        effective_from=GPT_6_1_SOL_PRICING_EFFECTIVE_FROM,
        request_pricing_contract=LARGE_CONTEXT_API_PRICING,
    ),
    _effective_rate(
        "gpt-6-sol",
        input_per_1m=2.00,
        cached_input_per_1m=0.20,
        output_per_1m=10.00,
        cache_write_input_per_1m=2.50,
        effective_from=GPT_6_SOL_LUNA_API_EFFECTIVE_FROM,
        request_pricing_contract=LARGE_CONTEXT_API_PRICING,
    ),
    _effective_rate(
        "gpt-6-luna",
        input_per_1m=0.10,
        cached_input_per_1m=0.01,
        output_per_1m=0.50,
        cache_write_input_per_1m=0.125,
        effective_from=GPT_6_SOL_LUNA_API_EFFECTIVE_FROM,
        request_pricing_contract=LARGE_CONTEXT_API_PRICING,
    ),
    _effective_rate(
        "gpt-6-astra",
        input_per_1m=10.00,
        cached_input_per_1m=1.00,
        output_per_1m=50.00,
        cache_write_input_per_1m=12.50,
        effective_from=GPT_6_ASTRA_PRICING_EFFECTIVE_FROM,
        request_pricing_contract=LARGE_CONTEXT_API_PRICING,
    ),
    _effective_rate(
        "gpt-5.6-sol",
        input_per_1m=5.00,
        cached_input_per_1m=0.50,
        output_per_1m=30.00,
        cache_write_input_per_1m=6.25,
        effective_from=GPT_5_6_API_EFFECTIVE_FROM,
        aliases=("gpt-5.6",),
        request_pricing_contract=LARGE_CONTEXT_API_PRICING,
    ),
    _effective_rate(
        "gpt-5.6-terra",
        input_per_1m=2.50,
        cached_input_per_1m=0.25,
        output_per_1m=15.00,
        cache_write_input_per_1m=3.125,
        effective_from=GPT_5_6_API_EFFECTIVE_FROM,
        request_pricing_contract=LARGE_CONTEXT_API_PRICING,
    ),
    _effective_rate(
        "gpt-5.6-luna",
        input_per_1m=1.00,
        cached_input_per_1m=0.10,
        output_per_1m=6.00,
        cache_write_input_per_1m=1.25,
        effective_from=GPT_5_6_API_EFFECTIVE_FROM,
        request_pricing_contract=LARGE_CONTEXT_API_PRICING,
    ),
    _effective_rate(
        "gpt-5.6-terra",
        input_per_1m=2.00,
        cached_input_per_1m=0.20,
        output_per_1m=12.00,
        cache_write_input_per_1m=2.50,
        effective_from=GPT_5_6_TERRA_LUNA_API_REDUCTION_EFFECTIVE_FROM,
        request_pricing_contract=LARGE_CONTEXT_API_PRICING,
    ),
    _effective_rate(
        "gpt-5.6-luna",
        input_per_1m=0.20,
        cached_input_per_1m=0.02,
        output_per_1m=1.20,
        cache_write_input_per_1m=0.25,
        effective_from=GPT_5_6_TERRA_LUNA_API_REDUCTION_EFFECTIVE_FROM,
        request_pricing_contract=LARGE_CONTEXT_API_PRICING,
    ),
    _effective_rate(
        "gpt-5.6-sol",
        input_per_1m=4.00,
        cached_input_per_1m=0.40,
        output_per_1m=20.00,
        cache_write_input_per_1m=5.00,
        effective_from=GPT_5_6_SOL_API_REDUCTION_EFFECTIVE_FROM,
        aliases=("gpt-5.6",),
        request_pricing_contract=LARGE_CONTEXT_API_PRICING,
    ),
    _effective_rate(
        "gpt-5.5", input_per_1m=5.00, cached_input_per_1m=0.50, output_per_1m=30.00
    ),
    _effective_rate(
        "gpt-5.4-mini", input_per_1m=0.75, cached_input_per_1m=0.075, output_per_1m=4.50
    ),
    _effective_rate(
        "gpt-5.4", input_per_1m=2.50, cached_input_per_1m=0.25, output_per_1m=15.00
    ),
    _effective_rate(
        "gpt-5.3-codex",
        input_per_1m=1.75,
        cached_input_per_1m=0.175,
        output_per_1m=14.00,
    ),
    _effective_rate(
        "gpt-5.3", input_per_1m=1.75, cached_input_per_1m=0.175, output_per_1m=14.00
    ),
)

CODEX_CREDIT_RATE_SCHEDULE: tuple[EffectiveModelRate, ...] = (
    _effective_rate(
        "gpt-6.3-astra",
        input_per_1m=200.0,
        cached_input_per_1m=10.0,
        output_per_1m=1_000.0,
        effective_from=GPT_6_3_ASTRA_PRICING_EFFECTIVE_FROM,
    ),
    _effective_rate(
        "gpt-6.2-astra",
        input_per_1m=200.0,
        cached_input_per_1m=10.0,
        output_per_1m=1_000.0,
        effective_from=GPT_6_2_PRICING_EFFECTIVE_FROM,
    ),
    _effective_rate(
        "gpt-6.2-sol",
        input_per_1m=50.0,
        cached_input_per_1m=2.5,
        output_per_1m=250.0,
        effective_from=GPT_6_2_PRICING_EFFECTIVE_FROM,
    ),
    _effective_rate(
        "gpt-6.1-terra",
        input_per_1m=25.0,
        cached_input_per_1m=1.25,
        output_per_1m=125.0,
        effective_from=GPT_6_1_TERRA_PRICING_EFFECTIVE_FROM,
    ),
    _effective_rate(
        AUTO_REVIEW_MODEL,
        input_per_1m=0.0,
        cached_input_per_1m=0.0,
        output_per_1m=0.0,
        effective_from=AUTO_REVIEW_FREE_FROM,
    ),
    _effective_rate(
        "gpt-6.1-sol",
        input_per_1m=50.0,
        cached_input_per_1m=2.5,
        output_per_1m=250.0,
        effective_from=GPT_6_1_SOL_PRICING_EFFECTIVE_FROM,
    ),
    _effective_rate(
        "gpt-6-sol",
        input_per_1m=50.0,
        cached_input_per_1m=5.0,
        output_per_1m=250.0,
        effective_from=GPT_6_SOL_LUNA_API_EFFECTIVE_FROM,
    ),
    _effective_rate(
        "gpt-6-luna",
        input_per_1m=2.5,
        cached_input_per_1m=0.25,
        output_per_1m=12.5,
        effective_from=GPT_6_SOL_LUNA_API_EFFECTIVE_FROM,
    ),
    _effective_rate(
        "gpt-6-astra",
        input_per_1m=250.0,
        cached_input_per_1m=25.0,
        output_per_1m=1_250.0,
        effective_from=GPT_6_ASTRA_PRICING_EFFECTIVE_FROM,
    ),
    _effective_rate(
        "gpt-5.6-sol",
        input_per_1m=125.0,
        cached_input_per_1m=12.5,
        output_per_1m=750.0,
        effective_from=GPT_5_6_CREDIT_EFFECTIVE_FROM,
        aliases=("gpt-5.6",),
    ),
    _effective_rate(
        "gpt-5.6-terra",
        input_per_1m=62.5,
        cached_input_per_1m=6.25,
        output_per_1m=375.0,
        effective_from=GPT_5_6_CREDIT_EFFECTIVE_FROM,
    ),
    _effective_rate(
        "gpt-5.6-luna",
        input_per_1m=25.0,
        cached_input_per_1m=2.5,
        output_per_1m=150.0,
        effective_from=GPT_5_6_CREDIT_EFFECTIVE_FROM,
    ),
    _effective_rate(
        "gpt-5.6-sol",
        input_per_1m=100.0,
        cached_input_per_1m=10.0,
        output_per_1m=500.0,
        effective_from=GPT_5_6_CURRENT_CREDIT_EFFECTIVE_FROM,
        aliases=("gpt-5.6",),
    ),
    _effective_rate(
        "gpt-5.6-terra",
        input_per_1m=50.0,
        cached_input_per_1m=5.0,
        output_per_1m=300.0,
        effective_from=GPT_5_6_CURRENT_CREDIT_EFFECTIVE_FROM,
    ),
    _effective_rate(
        "gpt-5.6-luna",
        input_per_1m=5.0,
        cached_input_per_1m=0.5,
        output_per_1m=30.0,
        effective_from=GPT_5_6_CURRENT_CREDIT_EFFECTIVE_FROM,
    ),
    _effective_rate(
        "gpt-5.5", input_per_1m=125.0, cached_input_per_1m=12.5, output_per_1m=750.0
    ),
    _effective_rate(
        "gpt-5.4-mini",
        input_per_1m=18.75,
        cached_input_per_1m=1.875,
        output_per_1m=113.0,
    ),
    _effective_rate(
        "gpt-5.4", input_per_1m=62.5, cached_input_per_1m=6.25, output_per_1m=375.0
    ),
    _effective_rate(
        "gpt-5.3-codex",
        input_per_1m=43.75,
        cached_input_per_1m=4.375,
        output_per_1m=350.0,
    ),
    _effective_rate(
        "gpt-5.2", input_per_1m=43.75, cached_input_per_1m=4.375, output_per_1m=350.0
    ),
)


def rate_for_model(model: str, at: datetime | None = None) -> ModelRate | None:
    return _rate_for_model(API_PRICING_USD_SCHEDULE, model, at)


def credit_rate_for_model(model: str, at: datetime | None = None) -> ModelRate | None:
    return _rate_for_model(CODEX_CREDIT_RATE_SCHEDULE, model, at)


def _rate_for_model(
    schedule: tuple[EffectiveModelRate, ...],
    model: str,
    at: datetime | None = None,
) -> ModelRate | None:
    entry = _schedule_entry_for_model(schedule, model, at)
    if entry is None:
        return None
    return entry.rate


def estimate_cost(
    usage: TokenUsage, model: str, at: datetime | None = None
) -> CostBreakdown | None:
    entry = _schedule_entry_for_model(API_PRICING_USD_SCHEDULE, model, at)
    if entry is None:
        return None
    return cost_for_entry(usage, entry)


def cost_for_entry(usage: TokenUsage, entry: EffectiveModelRate) -> CostBreakdown:
    """Value one response using its resolved effective entry, including context tier."""
    rate = entry.rate_for_usage(usage)

    ordinary_input_usd = usage.ordinary_input_tokens / 1_000_000 * rate.input_per_1m
    cached_input_usd = usage.cached_input_tokens / 1_000_000 * rate.cached_input_per_1m
    cache_write_input_usd = (
        usage.cache_write_input_tokens
        / 1_000_000
        * rate.resolved_cache_write_input_per_1m
    )
    output_usd = usage.output_tokens / 1_000_000 * rate.output_per_1m
    return CostBreakdown(
        ordinary_input_usd=ordinary_input_usd,
        cached_input_usd=cached_input_usd,
        cache_write_input_usd=cache_write_input_usd,
        output_usd=output_usd,
        total_usd=ordinary_input_usd
        + cached_input_usd
        + cache_write_input_usd
        + output_usd,
    )


def estimate_codex_credits(
    usage: TokenUsage, model: str, at: datetime | None = None
) -> CreditBreakdown | None:
    rate = credit_rate_for_model(model, at=at)
    if rate is None:
        return None
    return credits_for_rate(usage, rate)


def credits_for_rate(usage: TokenUsage, rate: ModelRate) -> CreditBreakdown:

    ordinary_input_credits = usage.ordinary_input_tokens / 1_000_000 * rate.input_per_1m
    cache_write_input_credits = (
        usage.cache_write_input_tokens / 1_000_000 * rate.input_per_1m
    )
    uncached_input_credits = ordinary_input_credits + cache_write_input_credits
    cached_input_credits = (
        usage.cached_input_tokens / 1_000_000 * rate.cached_input_per_1m
    )
    output_credits = usage.output_tokens / 1_000_000 * rate.output_per_1m
    return CreditBreakdown(
        uncached_input_credits=uncached_input_credits,
        ordinary_input_credits=ordinary_input_credits,
        cache_write_input_credits=cache_write_input_credits,
        cached_input_credits=cached_input_credits,
        output_credits=output_credits,
        total_credits=uncached_input_credits + cached_input_credits + output_credits,
    )
