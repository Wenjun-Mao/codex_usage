

from codex_usage.report_tables import (
    _partial_amount,
)


def test_tiny_estimated_credit_remains_visible_when_rounded() -> None:
    assert _partial_amount(0.001, 0, 1, "", decimals=2) == "&lt;0.01"
    assert _partial_amount(0, 0, 1, "", decimals=2) == "0.00"
    assert _partial_amount(0, 1, 1, "", decimals=2) == (
        '<span aria-label="No published rate">—</span>'
    )
