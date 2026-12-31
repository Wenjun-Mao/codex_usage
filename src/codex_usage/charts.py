from __future__ import annotations

import html

from codex_usage.report_breakdown_view import (
    ModelLegendItem,
    ModelMixPoint,
    ModelSegmentPoint,
    ProjectBreakdownPoint,
    RoleGroupPoint,
)
from codex_usage.report_numbers import comparison_cost, covered
from codex_usage.report_view import DailyPoint, HourlyCell


def render_daily_cost_svg(
    points: list[DailyPoint], *, title: str = "Daily API-equivalent cost trend", incomplete: bool = False
) -> str:
    if not points:
        return _empty_usage(title, incomplete, "daily ")

    max_cost = max(point.cost_usd for point in points)
    if max_cost <= 0:
        return _empty_svg(title, "No priced daily cost is available for this range.")

    wide_ticks = _tick_indices(len(points), 8)
    medium_ticks = _tick_indices(len(points), 5)
    narrow_ticks = _tick_indices(len(points), 3)

    granularity = points[0].granularity
    min_width = {"day": 42, "week": 64, "month": 72}.get(granularity, 42)
    chunks = [
        f'<div class="daily-bar-chart temporal-{_esc(granularity)}" '
        f'style="--bar-count: {len(points)}; --bar-min-width: {min_width}px" '
        f'role="img" aria-label="{_esc(title)}">'
    ]
    period = {"day": "day", "week": "week", "month": "month"}.get(granularity, "period")
    max_label = comparison_cost(max_cost, 0, 0)
    chunks.append(f'<div class="chart-max-label">{_esc(max_label)} max {period}</div>')
    chunks.append('<div class="daily-bars">')
    for index, point in enumerate(points):
        height_pct = max(1.0, point.cost_usd / max_cost * 100) if point.cost_usd else 0
        main_text = point.tooltip_label or point.key
        cost = comparison_cost(point.cost_usd, point.unpriced_tokens, point.total_tokens, 4)
        detail_text = f"{cost} | {_fmt_int(point.total_tokens)} tokens"
        aria_text = f"{main_text}: {detail_text.replace(' | ', ', ')}"
        chunks.append(
            '<span class="daily-bar-slot">'
            f'<span class="chart-bar-hit daily-bar-hit" tabindex="0" aria-label="{_esc(aria_text)}">'
            f'<span class="daily-bar-fill" style="height: {height_pct:.2f}%"></span>'
            f"{_chart_tooltip(main_text, detail_text)}"
            "</span>"
            f'<span class="daily-bar-label{_tick_classes(index, wide_ticks, medium_ticks, narrow_ticks)}">'
            f"{_esc(point.label)}</span>"
            "</span>"
        )
    chunks.append("</div></div>")
    return "".join(chunks)


def _tick_indices(point_count: int, maximum: int) -> set[int]:
    if point_count <= maximum:
        return set(range(point_count))
    return {
        round(position * (point_count - 1) / (maximum - 1))
        for position in range(maximum)
    }


def _tick_classes(
    index: int,
    wide_ticks: set[int],
    medium_ticks: set[int],
    narrow_ticks: set[int],
) -> str:
    classes = []
    if index in wide_ticks:
        classes.append("tick-wide")
    if index in medium_ticks:
        classes.append("tick-medium")
    if index in narrow_ticks:
        classes.append("tick-narrow")
    return "" if not classes else " " + " ".join(classes)


def render_hourly_heatmap_html(cells: list[HourlyCell], *, incomplete: bool = False) -> str:
    title = "Hourly API-equivalent cost heatmap"
    if not cells:
        return _empty_usage(title, incomplete, "hourly ")

    days = sorted({cell.day for cell in cells})
    by_key = {(cell.day, cell.hour): cell for cell in cells}
    max_cost = max(cell.cost_usd for cell in cells)
    if max_cost <= 0:
        return _empty_svg(title, "No priced hourly cost is available for this range.")

    chunks = [
        '<div class="heatmap-grid" role="grid" aria-label="Hourly API-equivalent cost heatmap">'
    ]
    chunks.append('<span class="heatmap-corner" aria-hidden="true"></span>')
    for hour in range(24):
        label = f"{hour:02d}" if hour % 3 == 0 else ""
        chunks.append(
            f'<span class="heatmap-hour" role="columnheader" aria-label="{hour:02d}:00">{label}</span>'
        )

    for day_index, day in enumerate(days):
        chunks.append(
            f'<span class="heatmap-day" role="rowheader">{_esc(_short_day(day))}</span>'
        )
        for hour in range(24):
            cell = by_key.get((day, hour))
            value = cell.cost_usd if cell else 0.0
            heat_class = _heat_class(value / max_cost if max_cost else 0)
            main_text = f"{day} {hour:02d}:00"
            detail_text = (
                f"{comparison_cost(value, cell.unpriced_tokens, cell.total_tokens, 4)} | {_fmt_int(cell.total_tokens)} tokens"
                if cell
                else ("No verified usage" if incomplete else "No usage")
            )
            aria_text = f"{main_text}: {detail_text.replace(' | ', ', ')}"
            chunks.append(
                f'<span class="heatmap-cell heat-cell {heat_class}" role="gridcell" tabindex="0" '
                f'aria-label="{_esc(aria_text)}">'
                '<span class="heatmap-tooltip" aria-hidden="true">'
                f'<span class="heatmap-tooltip-main">{_esc(main_text)}</span>'
                f'<span class="heatmap-tooltip-detail">{_esc(detail_text)}</span>'
                "</span>"
                "</span>"
            )
    chunks.append("</div>")
    return "".join(chunks)


def _empty_usage(title: str, incomplete: bool, interval: str = "") -> str:
    note = "No verified usage for this range." if incomplete else f"No {interval}usage found for this range."
    return _empty_svg(title, note)


def render_project_breakdown_chart(
    points: list[ProjectBreakdownPoint], legend: list[ModelLegendItem], *, incomplete: bool = False
) -> str:
    title = "Top projects by selected metric"
    if not points:
        return _empty_usage(title, incomplete)

    role_max_tokens: dict[str, int | float] = {
        "root": max(point.root_tokens for point in points) or 1,
        "subagent": max(point.subagent_tokens for point in points) or 1,
    }
    role_max_costs: dict[str, int | float] = {
        "root": max(point.root_cost_usd for point in points),
        "subagent": max(point.subagent_cost_usd for point in points),
    }
    chunks = [
        f'<div class="project-breakdown-chart" role="group" aria-label="{_esc(title)}">',
        f'<div class="project-breakdown-matrix" role="table" aria-label="{_esc(title)}">',
        '<div class="project-breakdown-header" role="row">',
        '<span class="project-column-heading" role="columnheader">Project</span>',
        '<span class="role-column-heading" role="columnheader">Root tasks</span>',
        '<span class="role-column-heading" role="columnheader">Subagents</span>',
        '<span class="project-total-heading" role="columnheader">Total</span>',
        "</div>",
    ]
    for point in points:
        row_html = (
            f'<div class="project-breakdown-row" role="row" data-project-key="{_esc(point.key)}">'
            f'<span class="breakdown-bar-label" role="rowheader">{_esc(point.label)}</span>'
            f'{_render_role_cell(point, "root", role_max_tokens["root"], role_max_costs["root"])}'
            f'{_render_role_cell(point, "subagent", role_max_tokens["subagent"], role_max_costs["subagent"])}'
            f'<span class="breakdown-bar-value" role="cell">{_esc(_breakdown_value(point))}</span>'
            "</div>"
        )
        chunks.append(row_html)
    chunks.append("</div>")
    chunks.append(_render_model_legend(legend))
    chunks.append("</div>")
    return "".join(chunks)


def render_model_mix_chart(points: list[ModelMixPoint], *, incomplete: bool = False) -> str:
    title = "Model mix by selected metric"
    if not points:
        return _empty_usage(title, incomplete)

    max_tokens = max(point.total_tokens for point in points) or 1
    max_cost_usd = max(point.cost_usd for point in points)
    chunks = [f'<div class="model-mix-chart" role="group" aria-label="{_esc(title)}">']
    for point in points:
        token_width = point.total_tokens / max_tokens * 100
        cost_width = point.cost_usd / max_cost_usd * 100 if max_cost_usd else 0
        detail = _detail_text(point)
        aria = f"{point.label}, {detail.replace(' | ', ', ')}"
        chunks.append(
            '<div class="model-mix-row">'
            f'<span class="breakdown-bar-label">{_esc(point.label)}</span>'
            '<div class="model-mix-track">'
            f'<span class="model-mix-fill model-color-slot-{point.color_slot}" '
            f'style="--token-width:{token_width:.4f}%;--cost-width:{cost_width:.4f}%" '
            f'tabindex="0" aria-label="{_esc(aria)}">'
            f"{_chart_tooltip(point.label, detail)}"
            "</span></div>"
            f'<span class="breakdown-bar-value">{_esc(_breakdown_value(point))}</span>'
            "</div>"
        )
    chunks.append("</div>")
    return "".join(chunks)


def _render_role_cell(
    point: ProjectBreakdownPoint,
    role_name: str,
    max_tokens: int | float,
    max_cost_usd: int | float,
) -> str:
    role = next((item for item in point.roles if item.role == role_name), None)
    label = "Root tasks" if role_name == "root" else "Subagents"
    role_class = f"project-role-cell-{role_name}"
    if role is None:
        share = "0.0%" if point.cost_usd else "N/A"
        aria = f"{point.label} {label}, no usage"
        return (
            f'<div class="project-role-cell {role_class}" role="cell" '
            f'data-role-label="{_esc(label)}" aria-label="{_esc(aria)}">'
            '<div class="project-role-metric">'
            '<span class="project-role-metric-total">0</span>'
            '<span aria-hidden="true">|</span><span class="project-role-metric-cost">$0.00</span>'
            '<span aria-hidden="true">|</span>'
            '<span class="project-role-share project-role-token-share">0.0%</span>'
            f'<span class="project-role-share project-role-cost-share">{share}</span>'
            "</div>"
            '<div class="project-role-track"></div>'
            "</div>"
        )

    token_width = role.total_tokens / max_tokens * 100 if max_tokens else 0
    cost_width = role.cost_usd / max_cost_usd * 100 if max_cost_usd else 0
    cost = comparison_cost(role.cost_usd, role.unpriced_tokens, role.total_tokens)
    return (
        f'<div class="project-role-cell {role_class}" role="cell" '
        f'data-role-label="{_esc(label)}">'
        '<div class="project-role-metric">'
        f'<span class="project-role-metric-total">{_fmt_compact(role.total_tokens)}</span>'
        f'<span aria-hidden="true">|</span><span class="project-role-metric-cost">{_esc(cost)}</span>'
        '<span aria-hidden="true">|</span>'
        f'<span class="project-role-share project-role-token-share">{role.project_share:.1%}</span>'
        f'<span class="project-role-share project-role-cost-share">{_cost_share(point, role)}</span>'
        "</div>"
        '<div class="project-role-track">'
        f'<div class="project-role-fill" style="--token-width:{token_width:.4f}%;--cost-width:{cost_width:.4f}%">'
        f"{_render_role_group(point, role)}"
        "</div></div></div>"
    )


def _render_role_group(point: ProjectBreakdownPoint, role: RoleGroupPoint) -> str:
    role_aria = (
        f"{point.label} {role.label}, {_fmt_int(role.total_tokens)} tokens, "
        f"{comparison_cost(role.cost_usd, role.unpriced_tokens, role.total_tokens, 4)}, "
        f"{role.project_share:.1%} of project tokens, {_contribution(point, role)}"
    )
    segments = []
    for segment in role.segments:
        token_width = (
            segment.total_tokens / role.total_tokens * 100 if role.total_tokens else 0
        )
        cost_width = segment.cost_usd / role.cost_usd * 100 if role.cost_usd else 0
        tooltip_title = f"{point.label} · {role.label} · {segment.label}"
        tooltip_detail = _detail_text(segment, point)
        segment_aria = f"{point.label}, {role.label}, {segment.label}, {tooltip_detail.replace(' | ', ', ')}"
        segments.append(
            f'<span class="model-segment model-color-slot-{segment.color_slot}" '
            f'style="--token-width:{token_width:.4f}%;--cost-width:{cost_width:.4f}%" tabindex="0" '
            f'aria-label="{_esc(segment_aria)}">'
            '<span class="chart-tooltip" aria-hidden="true">'
            f"<strong>{_esc(tooltip_title)}</strong><span>{_esc(tooltip_detail)}</span>"
            "</span></span>"
        )
    return (
        f'<div class="project-role-group" role="group" aria-label="{_esc(role_aria)}">'
        + "".join(segments)
        + "</div>"
    )


def _render_model_legend(legend: list[ModelLegendItem]) -> str:
    items = "".join(
        '<span class="model-legend-item">'
        f'<span class="model-swatch" aria-hidden="true"><span class="model-color-slot-{item.color_slot}"></span></span>'
        f"{_esc(item.label)}</span>"
        for item in legend
    )
    return f'<div class="model-legend" aria-label="Model colors">{items}</div>'


def _cost_share(project: ProjectBreakdownPoint, part: RoleGroupPoint | ModelSegmentPoint) -> str:
    if not project.cost_usd or part.unpriced_tokens == part.total_tokens:
        return "N/A"
    return f"{part.project_cost_share:.1%}"


def _contribution(project: ProjectBreakdownPoint, part: RoleGroupPoint | ModelSegmentPoint) -> str:
    pct = _cost_share(project, part)
    if pct == "N/A":
        return "Project API cost share unavailable"
    known = "known " if project.unpriced_tokens else ""
    return f"{pct} of {known}project API cost"


def _breakdown_value(point: ProjectBreakdownPoint | ModelMixPoint) -> str:
    cost = comparison_cost(point.cost_usd, point.unpriced_tokens, point.total_tokens)
    credits = covered(_fmt_credits(point.total_credits), point.credit_unpriced_tokens, point.total_tokens)
    value = f"{_fmt_compact(point.total_tokens)} | {cost} | {credits} cr"
    if point.unpriced_tokens:
        value += f" | {_fmt_compact(point.unpriced_tokens)} API excl."
    if point.credit_unpriced_tokens:
        value += f" | {_fmt_compact(point.credit_unpriced_tokens)} no credit"
    return value


def _detail_text(
    part: ModelMixPoint | ModelSegmentPoint, project: ProjectBreakdownPoint | None = None
) -> str:
    detail = f"{_fmt_int(part.total_tokens)} tokens"
    if isinstance(part, ModelSegmentPoint):
        detail += f" | {part.project_share:.1%} of project tokens"
    detail += f" | {comparison_cost(part.cost_usd, part.unpriced_tokens, part.total_tokens, 4)}"
    if project is not None and isinstance(part, ModelSegmentPoint):
        detail += f" | {_contribution(project, part)}"
    credits = covered(_fmt_credits(part.total_credits), part.credit_unpriced_tokens, part.total_tokens)
    detail += f" | {credits} credits"
    if part.unpriced_tokens:
        detail += f" | {_fmt_int(part.unpriced_tokens)} API-excluded"
    if part.credit_unpriced_tokens:
        detail += f" | {_fmt_int(part.credit_unpriced_tokens)} without credit rates"
    return detail


def _empty_svg(title: str, message: str) -> str:
    width = 920
    height = 150
    return (
        _svg_open(width, height, title)
        + f'<text class="empty-chart" x="24" y="78">{_esc(message)}</text>'
        + "</svg>"
    )


def _chart_tooltip(main_text: str, detail_text: str) -> str:
    return (
        '<span class="chart-tooltip" aria-hidden="true">'
        f'<span class="chart-tooltip-main">{_esc(main_text)}</span>'
        f'<span class="chart-tooltip-detail">{_esc(detail_text)}</span>'
        "</span>"
    )


def _svg_open(width: int, height: int, title: str) -> str:
    return (
        f'<svg class="chart-svg" role="img" aria-label="{_esc(title)}" '
        f'viewBox="0 0 {width} {height}" width="{width}" height="{height}" xmlns="http://www.w3.org/2000/svg">'
        f"<title>{_esc(title)}</title>"
    )


def _heat_class(ratio: float) -> str:
    ratio = max(0.0, min(1.0, ratio))
    if ratio == 0:
        return "heat-0"
    bucket = min(5, max(1, int(ratio * 5 + 0.999)))
    return f"heat-{bucket}"


def _short_day(value: str) -> str:
    parts = value.split("-")
    if len(parts) == 3:
        return f"{parts[1]}/{parts[2]}"
    return value


def _truncate(value: str, max_length: int) -> str:
    if len(value) <= max_length:
        return value
    return value[: max_length - 1] + "..."


def _esc(value: str) -> str:
    return html.escape(value, quote=True)


def _fmt_int(value: int) -> str:
    return f"{value:,}"


def _fmt_compact(value: int) -> str:
    if value >= 1_000_000_000:
        return f"{value / 1_000_000_000:.1f}B"
    if value >= 1_000_000:
        return f"{value / 1_000_000:.1f}M"
    if value >= 1_000:
        return f"{value / 1_000:.1f}K"
    return str(value)


def _fmt_credits(value: float) -> str:
    if value >= 1_000:
        return f"{value:,.0f}"
    return f"{value:,.1f}"
