

import codex_usage.pricing as pricing


def test_pricing_table_date_covers_latest_verified_rates() -> None:
    assert pricing.PRICING_AS_OF == "2026-12-11"
