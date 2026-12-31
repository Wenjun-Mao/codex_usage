from __future__ import annotations

from dataclasses import dataclass
from datetime import date, datetime, timedelta
from pathlib import Path

from codex_usage.aggregation import AggregateRow, UsageSummary
from codex_usage.project_economics import ProjectEconomicsReport
from codex_usage.report_breakdown import ReportBreakdown
from codex_usage.report_breakdown_view import (
    BreakdownView,
    ModelLegendItem,
    ModelMixPoint,
    ProjectBreakdownPoint,
    build_breakdown_view,
)
from codex_usage.report_numbers import covered, pricing_coverage

PROJECT_CHART_LIMIT = 12


@dataclass(frozen=True)
class KpiCard:
    label: str
    value: str
    detail: str


@dataclass(frozen=True)
class DailyPoint:
    key: str
    label: str
    total_tokens: int
    cost_usd: float
    unpriced_tokens: int
    tooltip_label: str = ""
    granularity: str = "day"


@dataclass(frozen=True)
class HourlyCell:
    day: str
    hour: int
    total_tokens: int
    cost_usd: float
    unpriced_tokens: int


@dataclass(frozen=True)
class ReportViewModel:
    generated_at: datetime
    range_name: str
    sessions_dirs: list[Path]
    files_scanned: int
    files_archived: int
    files_retained_missing: int
    storage_roots: tuple[str, ...]
    total: UsageSummary
    kpis: list[KpiCard]
    daily_points: list[DailyPoint]
    weekly_points: list[DailyPoint]
    monthly_points: list[DailyPoint]
    hourly_cells: list[HourlyCell]
    breakdown_view: BreakdownView
    cost_view: BreakdownView
    model_legend: list[ModelLegendItem]
    project_points: list[ProjectBreakdownPoint]
    project_detail_points: tuple[ProjectBreakdownPoint, ...]
    model_points: list[ModelMixPoint]
    daily_rows: list[AggregateRow]
    hourly_rows: list[AggregateRow]
    project_rows: list[AggregateRow]
    model_rows: list[AggregateRow]
    uses_period_trend: bool
    project_economics: ProjectEconomicsReport | None

    @property
    def has_usage(self) -> bool:
        return self.total.usage.total_tokens > 0

    @property
    def has_partial_cost(self) -> bool:
        return self.total.cost.unpriced_tokens > 0

    @property
    def has_codex_credit_estimates(self) -> bool:
        return self.total.credits.total_credits > 0

    @property
    def no_price_data_tokens(self) -> int:
        return sum(
            min(row.cost.unpriced_tokens, row.credits.unpriced_tokens)
            for row in self.model_rows
            if row.cost.unpriced_tokens > 0 and row.credits.unpriced_tokens > 0
        )


def build_report_view_model(
    *,
    generated_at: datetime,
    range_name: str,
    total: UsageSummary,
    daily_rows: list[AggregateRow],
    hourly_rows: list[AggregateRow],
    breakdown: ReportBreakdown,
    sessions_dirs: list[Path],
    files_scanned: int,
    files_archived: int = 0,
    files_retained_missing: int = 0,
    storage_roots: list[str] | tuple[str, ...] | None = None,
    uses_period_trend: bool = False,
    project_economics: ProjectEconomicsReport | None = None,
) -> ReportViewModel:
    breakdown_view = build_breakdown_view(breakdown)
    cost_view = (build_breakdown_view(breakdown.cost_projection)
                 if breakdown.cost_projection is not None else breakdown_view)
    daily_points = [_daily_point(row) for row in daily_rows]
    weekly_points, monthly_points = _build_all_history_points(
        daily_points, range_name, uses_period_trend
    )
    return ReportViewModel(
        generated_at=generated_at,
        range_name=range_name,
        sessions_dirs=sessions_dirs,
        files_scanned=files_scanned,
        files_archived=files_archived,
        files_retained_missing=files_retained_missing,
        storage_roots=tuple(storage_roots or [str(path) for path in sessions_dirs]),
        total=total,
        kpis=_build_kpis(total),
        daily_points=daily_points,
        weekly_points=weekly_points,
        monthly_points=monthly_points,
        hourly_cells=[cell for row in hourly_rows if (cell := _hourly_cell(row)) is not None],
        breakdown_view=breakdown_view,
        cost_view=cost_view.by_cost(),
        model_legend=list(breakdown_view.model_legend),
        project_points=list(breakdown_view.project_points[:PROJECT_CHART_LIMIT]),
        project_detail_points=breakdown_view.project_points,
        model_points=list(breakdown_view.model_points),
        daily_rows=daily_rows,
        hourly_rows=hourly_rows,
        project_rows=list(breakdown.project_rows),
        model_rows=list(breakdown.model_rows),
        uses_period_trend=uses_period_trend,
        project_economics=project_economics,
    )


def _build_kpis(total: UsageSummary) -> list[KpiCard]:
    cache_share = total.usage.cached_input_tokens / total.usage.input_tokens if total.usage.input_tokens else 0
    tokens = total.usage.total_tokens
    cost = covered(_summary_money(total.cost.total_usd), total.cost.unpriced_tokens, tokens)
    credit = covered(_fmt_credits(total.credits.total_credits), total.credits.unpriced_tokens, tokens)
    priced_share = pricing_coverage(total.cost.unpriced_tokens, tokens)
    credit_share = pricing_coverage(total.credits.unpriced_tokens, tokens)
    api_excluded_detail = "models without USD API rates"
    if total.cost.unpriced_tokens and total.credits.unpriced_tokens == 0:
        api_excluded_detail = "covered by Codex credit rates"
    elif total.credits.unpriced_tokens:
        api_excluded_detail = f"{_fmt_int(total.credits.unpriced_tokens)} without credit rates"
    return [
        KpiCard("Total Tokens", _fmt_int(total.usage.total_tokens), f"{_fmt_int(total.record_count)} usage events"),
        KpiCard("API-Equivalent Cost", cost, f"{priced_share} of tokens priced"),
        KpiCard("Codex Credits", credit, f"{credit_share} of tokens credit-priced"),
        KpiCard("Cache Hit Share", f"{cache_share:.1%}", f"{_fmt_int(total.usage.cached_input_tokens)} cached input"),
        KpiCard("API-Excluded Tokens", _fmt_int(total.cost.unpriced_tokens), api_excluded_detail),
    ]


def _daily_point(row: AggregateRow) -> DailyPoint:
    return DailyPoint(
        key=row.key,
        label=_short_day_label(row.key),
        total_tokens=row.usage.total_tokens,
        cost_usd=row.cost.total_usd,
        unpriced_tokens=row.cost.unpriced_tokens,
        tooltip_label=row.key,
    )


def _build_all_history_points(
    daily_points: list[DailyPoint], range_name: str, uses_period_trend: bool
) -> tuple[list[DailyPoint], list[DailyPoint]]:
    """Build both local-calendar views without changing the ledger-owned daily series."""
    if (range_name != "all" and not uses_period_trend) or not daily_points:
        return [], []

    dated_points = [(_parse_day(point.key), point) for point in daily_points]
    if any(day is None for day, _ in dated_points):
        # The day aggregate contract normally makes this unreachable. Suppressing
        # derived views is safer than assigning a malformed local day to a period.
        return [], []

    points_by_day = [(day, point) for day, point in dated_points if day is not None]
    return (
        _aggregate_temporal_points(points_by_day, "week"),
        _aggregate_temporal_points(points_by_day, "month"),
    )


def _aggregate_temporal_points(
    points_by_day: list[tuple[date, DailyPoint]], granularity: str
) -> list[DailyPoint]:
    buckets: dict[date, list[DailyPoint]] = {}
    for day, point in points_by_day:
        bucket = (
            day - timedelta(days=day.weekday())
            if granularity == "week"
            else day.replace(day=1)
        )
        buckets.setdefault(bucket, []).append(point)

    points: list[DailyPoint] = []
    for bucket, values in sorted(buckets.items()):
        if granularity == "week":
            period_end = bucket + timedelta(days=6)
            key = f"{bucket.isoformat()} to {period_end.isoformat()}"
            label = f"{_month_abbreviation(bucket.month)} {bucket.day}"
            tooltip_label = _format_period(bucket, period_end)
        else:
            next_month = (
                bucket.replace(year=bucket.year + 1, month=1)
                if bucket.month == 12
                else bucket.replace(month=bucket.month + 1)
            )
            period_end = next_month - timedelta(days=1)
            key = bucket.strftime("%Y-%m")
            label = f"{_month_abbreviation(bucket.month)} {bucket.year}"
            tooltip_label = _format_period(bucket, period_end)
        points.append(
            DailyPoint(
                key=key,
                label=label,
                total_tokens=sum(point.total_tokens for point in values),
                cost_usd=sum(point.cost_usd for point in values),
                unpriced_tokens=sum(point.unpriced_tokens for point in values),
                tooltip_label=tooltip_label,
                granularity=granularity,
            )
        )
    return points


def _parse_day(value: str) -> date | None:
    try:
        return date.fromisoformat(value)
    except ValueError:
        return None


def _month_abbreviation(month: int) -> str:
    return (
        "Jan",
        "Feb",
        "Mar",
        "Apr",
        "May",
        "Jun",
        "Jul",
        "Aug",
        "Sep",
        "Oct",
        "Nov",
        "Dec",
    )[month - 1]


def _format_period(start: date, end: date) -> str:
    start_month = _month_abbreviation(start.month)
    end_month = _month_abbreviation(end.month)
    if start.year == end.year and start.month == end.month:
        return f"{start_month} {start.day}\u2013{end.day}, {start.year}"
    if start.year == end.year:
        return f"{start_month} {start.day}\u2013{end_month} {end.day}, {start.year}"
    return (
        f"{start_month} {start.day}, {start.year}\u2013"
        f"{end_month} {end.day}, {end.year}"
    )


def _hourly_cell(row: AggregateRow) -> HourlyCell | None:
    try:
        day, hour_text = row.key.split(" ", 1)
        hour = int(hour_text.split(":", 1)[0])
    except (ValueError, IndexError):
        return None
    if hour < 0 or hour > 23:
        return None
    return HourlyCell(
        day=day,
        hour=hour,
        total_tokens=row.usage.total_tokens,
        cost_usd=row.cost.total_usd,
        unpriced_tokens=row.cost.unpriced_tokens,
    )


def _short_day_label(value: str) -> str:
    parts = value.split("-")
    if len(parts) == 3:
        return f"{parts[1]}/{parts[2]}"
    return value


def _fmt_int(value: int) -> str:
    return f"{value:,}"


def _fmt_credits(value: float) -> str:
    from codex_usage.report_numbers import estimated_credits
    return estimated_credits(value)


def _summary_money(value: float) -> str:
    from codex_usage.report_numbers import summary_money
    return summary_money(value)
