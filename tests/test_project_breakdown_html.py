from __future__ import annotations

from datetime import UTC, datetime
from pathlib import Path

from codex_usage.aggregation import summarize_records
from codex_usage.models import UsageRecord
from codex_usage.report_breakdown import build_report_breakdown
from codex_usage.reporting import render_html_report


def test_project_breakdown_empty_state_and_styles_are_self_contained(
    tmp_path: Path,
) -> None:
    html = _render_report(tmp_path, [])

    # All-history reports pre-render both Week and Month cost views for local switching.
    assert html.count("<svg") == 5
    assert "No usage found for this range." in html
    assert "--model-0: #087f8c;" in html
    assert "--model-1: #c47f00;" in html
    assert "--model-2: #2e8b57;" in html
    assert "--model-7: #8b949f;" in html
    assert "body.vscode-high-contrast" in html
    assert ".model-segment:focus-visible" in html
    assert (
        'grid-template-areas: "project total" "root root" "subagent subagent";' in html
    )
    assert "<script" not in html
    assert " src=" not in html
    assert 'href="#report-view-usage"' in html
    assert 'href="#report-view-task-storage"' in html
    assert 'href="http://' not in html and 'href="https://' not in html


def test_breakdown_css_keeps_high_contrast_focus_and_boundaries_distinct(
    tmp_path: Path,
) -> None:
    html = _render_report(tmp_path, [])

    assert "--model-0: var(--text);" in html
    assert "--model-separator: var(--bg);" in html
    assert "--model-focus-inner: var(--bg);" in html
    assert "--model-focus-outer: var(--accent);" in html
    assert (
        "box-shadow: inset 0 0 0 2px var(--model-focus-inner), 0 0 0 2px var(--model-focus-outer);"
        in html
    )
    assert "box-shadow: inset 2px 0 0 var(--model-separator);" in html


def test_breakdown_css_uses_non_layout_segment_and_model_mix_boundaries(
    tmp_path: Path,
) -> None:
    html = _render_report(tmp_path, [])

    segment_css = html.split(".model-segment {", 1)[1].split("}", 1)[0]
    model_mix_css = html.rsplit(".model-mix-fill {", 1)[1].split("}", 1)[0]

    assert "border:" not in segment_css
    assert "min-width:" not in segment_css
    assert "border:" not in model_mix_css
    assert "min-width:" not in model_mix_css
    assert "width: var(--token-width, 0%);" in model_mix_css
    assert "box-shadow: inset 1px 0 0 var(--model-separator);" in html
    assert "box-shadow: inset 0 0 0 1px var(--model-separator);" in html


def test_project_role_fill_boundary_keeps_tooltips_outside_its_clip(
    tmp_path: Path,
) -> None:
    html = _render_report(tmp_path, [])

    role_group_css = html.split(".project-role-group {", 1)[1].split("}", 1)[0]

    assert "overflow: visible;" in role_group_css
    assert ".model-segment:first-child { border-radius: 3px 0 0 3px; }" in html
    assert ".model-segment:last-child { border-radius: 0 3px 3px 0; }" in html
    assert ".model-segment:only-child { border-radius: 3px; }" in html
    assert ".project-role-cell-root .model-segment:first-child .chart-tooltip" in html
    assert (
        ".project-role-cell-subagent .model-segment:last-child .chart-tooltip" in html
    )


def test_project_role_cells_reserve_space_for_metrics_and_tracks(
    tmp_path: Path,
) -> None:
    html = _render_report(tmp_path, [])

    assert ".project-role-metric {" in html
    assert ".project-role-track { min-width: 0; height: 30px;" in html
    assert (
        ".project-role-fill { min-width: 0; width: var(--token-width, 0%); height: 100%; }"
        in html
    )


def test_shared_comparison_container_allows_narrow_chart_scrollers_to_shrink(
    tmp_path: Path,
) -> None:
    html = _render_report(tmp_path, [])

    assert ".comparison-charts { display: grid; min-width: 0; gap: 24px; }" in html
    assert ".comparison-charts > .section { min-width: 0; }" in html


def test_model_mix_rows_share_one_track_grid(tmp_path: Path) -> None:
    html = _render_report(tmp_path, [])

    assert ".model-mix-row { display: contents; }" in html
    assert (
        "grid-template-columns: minmax(120px, 200px) minmax(220px, 1fr) max-content;"
        in html
    )


def _render_report(tmp_path: Path, records: list[UsageRecord]) -> str:
    output = tmp_path / "report.html"
    total = summarize_records(records)
    render_html_report(
        output_path=output,
        generated_at=datetime(2026, 8, 1, tzinfo=UTC),
        range_name="all",
        total=total,
        daily_rows=[],
        hourly_rows=[],
        breakdown=build_report_breakdown(records),
        sessions_dirs=[Path("sessions")],
        files_scanned=len(records),
    )
    return output.read_text(encoding="utf-8")
