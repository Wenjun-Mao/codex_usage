"""Keep a chart and its accessible accounting details on the same coverage basis."""
from __future__ import annotations

import html

from codex_usage.charts import (
    render_hourly_heatmap_html,
    render_model_mix_chart,
    render_project_breakdown_chart,
)
from codex_usage.report_tables import (
    render_aggregate_table,
    render_model_details_table,
    render_project_details_table,
    render_token_accounting_details,
)
from codex_usage.report_view import PROJECT_CHART_LIMIT, ReportViewModel


def render_hourly_section(view: ReportViewModel, *, incomplete: bool) -> str:
    return _chart_section(
        "Hourly Heatmap",
        render_hourly_heatmap_html(view.hourly_cells, incomplete=incomplete),
        render_aggregate_table(
            "Hourly Details", view.hourly_rows, section_id="hourly-details", incomplete=incomplete
        ),
        section_id="hourly-heatmap",
        scroll_class="heatmap-chart-scroll",
    )


def _variants(cost: str, tokens: str) -> str:
    if cost == tokens:
        return cost
    return (
        f'<div data-comparison-metric="cost">{cost}</div>'
        f'<div data-comparison-metric="tokens">{tokens}</div>'
    )


def render_comparison_section(view: ReportViewModel, *, project_coverage: str | None) -> str:
    incomplete = project_coverage is not None
    cost = view.cost_view
    projects = _variants(
        render_project_breakdown_chart(
            list(cost.project_points[:PROJECT_CHART_LIMIT]), list(cost.model_legend), incomplete=incomplete
        ),
        render_project_breakdown_chart(view.project_points, view.model_legend, incomplete=incomplete),
    )
    count = len(view.project_detail_points)
    if count > PROJECT_CHART_LIMIT:
        projects += (
            f'<p class="muted">Top {PROJECT_CHART_LIMIT} of {count:,} projects. '
            'All projects in Token Accounting.</p>'
        )
    project_section = _chart_section(
        "Project Breakdown",
        projects,
        render_project_details_table(
            "Project Details", view.project_detail_points, section_id="project-details", incomplete=incomplete
        ),
        section_id="project-breakdown",
        scroll_class="tooltip-chart-scroll",
        help_text="Root task token usage includes side chats stored in the parent task.",
        warning=project_coverage,
    )
    model_section = _chart_section(
        "Model Mix",
        _variants(
            render_model_mix_chart(list(cost.model_points), incomplete=incomplete),
            render_model_mix_chart(view.model_points, incomplete=incomplete),
        ),
        render_model_details_table(view.model_rows, incomplete=incomplete),
        section_id="model-mix",
        scroll_class="tooltip-chart-scroll",
    )
    return (
        '<section class="usage-comparison" aria-label="Usage chart comparison">'
        '<input class="comparison-scale-input" type="radio" name="usage-chart-scale" '
        'id="compare-scale-tokens" value="tokens">'
        '<input class="comparison-scale-input" type="radio" name="usage-chart-scale" '
        'id="compare-scale-cost" value="cost" checked>'
        '<div class="comparison-scale-toolbar">'
        '<span class="comparison-scale-label">Compare by</span>'
        '<span class="comparison-scale-options" role="group" aria-label="Compare chart bars by">'
        '<label for="compare-scale-tokens">Tokens</label>'
        '<label for="compare-scale-cost">API cost</label>'
        "</span></div>"
        '<div class="comparison-charts">'
        f"{project_section}"
        f"{model_section}"
        "</div></section><!-- observed-speed -->"
    )


def _chart_section(
    title: str,
    chart_html: str,
    table_html: str,
    *,
    section_id: str,
    scroll_class: str = "",
    help_text: str = "",
    warning: str | None = None,
) -> str:
    classes = "chart-scroll"
    if scroll_class:
        classes = f"{classes} {html.escape(scroll_class, quote=True)}"
    help_html = (
        f'<p class="muted section-help">{html.escape(help_text)}</p>'
        if help_text
        else ""
    )
    warning_html = f'<p class="notice warning">{html.escape(warning)}</p>' if warning else ""
    return (
        f'<section class="section" data-report-section="{html.escape(section_id, quote=True)}">'
        f"<h2>{html.escape(title)}</h2>"
        f"{help_html}"
        f"{warning_html}"
        f'<div class="{classes}">{chart_html}</div>'
        f"{render_token_accounting_details(table_html)}"
        "</section>"
    )
