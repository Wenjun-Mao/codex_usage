from __future__ import annotations

from datetime import UTC, datetime
from html.parser import HTMLParser
from pathlib import Path

from codex_usage.aggregation import (
    UsageSummary,
    ValuedUsageRecord,
)
from codex_usage.models import TokenUsage, UsageRecord
from codex_usage.project_economics import build_project_economics
from codex_usage.pricing import CostBreakdown, CreditBreakdown
from codex_usage.report_tables import render_project_economics_section


def test_project_model_comparison_preserves_model_grain_and_secondary_evidence() -> None:
    report = build_project_economics(
        (
            _valued_record("turn-a", "gpt-6.1-sol", 1_200, 0.00001234),
            _valued_record("turn-a", "gpt-6.1-sol", 1_200, 0.00001234),
            _valued_record("turn-a", "gpt-6-astra", 500, 0.00001235),
            _valued_record("turn-b", "gpt-6-astra", 500, 0.00001235),
            _valued_record("turn-c", "gpt-6-luna", 100, 0.0),
            _valued_record("turn-unpriced", "unknown-model-no-price", 80, 0.0, unpriced=80),
            _valued_record("", "unknown-model-no-turn", 40, 0.0, unpriced=40),
        )
    )

    markup = render_project_economics_section(report)

    assert '<table class="project-economics-models"' in markup
    assert 'aria-label="Per-model comparison for Research &amp; Tools"' in markup
    primary = markup.split('<table class="project-economics-models"', 1)[1].split(
        "</table>", 1
    )[0]
    assert "$0.0000123" in primary
    assert "$0.0000124" in primary
    assert "$0.00001234" in markup
    assert "$0.00001235" in markup
    assert "$0.0000" in markup
    assert "2.0" in markup and "2.4K" in markup
    assert "1.0" in markup and ">500<" in markup
    assert "Unavailable" in markup
    assert "Small sample" in markup
    assert "2 / 2 responses; 1 / 1 turns" in markup
    assert "0 / 1 responses; 0 / 1 turns" in markup
    assert "0 / 1 (0%); 1 missing turn IDs" in markup
    assert "0 / 40 (0%); 40 missing-turn tokens" in markup
    assert 'Exact: $0.00001234' in markup
    assert "Totals, shares, coverage and priceability" in markup


def test_primary_turn_cost_uses_fully_priced_model_turns_not_response_averages() -> None:
    report = build_project_economics((
        _valued_record("shared", "gpt-6.1-sol", 100, 0.1),
        _valued_record("shared", "gpt-6.1-sol", 100, 0.1),
        _valued_record("", "gpt-6.1-sol", 100, 99.0),
        _valued_record("shared", "gpt-6-astra", 100, 0.3),
        _valued_record("partial-a", "partial", 100, 0.2),
        _valued_record("partial-a", "partial", 100, 0.0, unpriced=100),
        _valued_record("partial-b", "partial", 100, 0.4),
        _valued_record("unpriced-turn", "no-priced-turns", 100, 0.2),
        _valued_record("unpriced-turn", "no-priced-turns", 100, 0.0, unpriced=100),
        _valued_record("zero", "gpt-6-luna", 100, 0.0),
        _valued_record("", "no-turn", 100, 0.5),
    ))
    parsed = _PrimaryRows()
    parsed.feed(render_project_economics_section(report))

    assert parsed.rows["gpt-6.1-sol"][1:3] == [
        ("$0.1000", "2 of 2 responses priceable"),
        ("$0.2000", "1 of 1 turns priceable"),
    ]
    assert parsed.rows["gpt-6-astra"][2] == ("$0.3000", "1 of 1 turns priceable")
    assert parsed.rows["partial"][1:3] == [
        ("$0.3000", "2 of 3 responses priceable"),
        ("$0.4000", "1 of 2 turns priceable"),
    ]
    assert parsed.rows["no-priced-turns"][1:3] == [
        ("$0.2000", "1 of 2 responses priceable"), ("Unavailable", ""),
    ]
    assert parsed.rows["gpt-6-luna"][2] == ("$0.0000", "1 of 1 turns priceable")
    assert parsed.rows["no-turn"][1:3] == [("Unavailable", ""), ("Unavailable", "")]
    assert all(len(row) == 6 for row in parsed.rows.values())


class _PrimaryRows(HTMLParser):
    def __init__(self):
        super().__init__()
        self.active = False
        self.rows = {}
        self.row = []
        self.cell = None
        self.title = ""

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "table":
            self.active = attrs.get("class") == "project-economics-models"
        elif self.active and tag == "tr":
            self.row = []
        elif self.active and tag in ("td", "th"):
            self.cell, self.title = [], ""
        elif self.active and tag == "span" and self.cell is not None:
            self.title = attrs.get("title", "")

    def handle_data(self, data):
        if self.active and self.cell is not None:
            self.cell.append(data)

    def handle_endtag(self, tag):
        if self.active and tag in ("td", "th"):
            self.row.append(("".join(self.cell), self.title))
            self.cell = None
        elif self.active and tag == "tr" and self.row[0][0] != "Model":
            self.rows[self.row[0][0]] = self.row
        elif tag == "table":
            self.active = False


def test_project_economics_empty_populations_remain_inspectable() -> None:
    markup = render_project_economics_section(build_project_economics(()))
    assert "No positive ledger usage is available for project economics." in markup
    assert render_project_economics_section(None) == ""


def _valued_record(
    turn_id: str,
    model: str,
    tokens: int,
    cost_usd: float,
    *,
    unpriced: int = 0,
) -> ValuedUsageRecord:
    usage = TokenUsage(input_tokens=tokens, total_tokens=tokens)
    return ValuedUsageRecord(
        record=UsageRecord(
            timestamp=datetime(2026, 9, 10, tzinfo=UTC),
            usage=usage,
            session_id="research-session",
            turn_id=turn_id,
            file_path=Path("synthetic.jsonl"),
            usage_role="root",
            model=model,
            project_key="research-tools",
            project_label="Research & Tools",
        ),
        summary=UsageSummary(
            usage=usage,
            cost=CostBreakdown(total_usd=cost_usd, unpriced_tokens=unpriced),
            credits=CreditBreakdown(unpriced_tokens=unpriced),
            record_count=1,
        ),
    )
