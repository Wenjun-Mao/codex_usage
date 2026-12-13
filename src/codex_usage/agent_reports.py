from __future__ import annotations

import hashlib
import html
import json
import sqlite3
import tempfile
from contextlib import nullcontext
from dataclasses import dataclass
from datetime import UTC, datetime
from pathlib import Path
from time import monotonic

from codex_usage import allowance_index
from codex_usage.aggregation import (
    aggregate_valued_records,
    filter_records_by_project_keys,
    resolve_report_range,
    resolve_timezone,
    summarize_valued_records,
)
from codex_usage.allowance_index import cached_allowance_pace, indexed_allowance_report
from codex_usage.agent_activity import agent_activity_csv, build_agent_activity
from codex_usage.agent_paths import ledger_database_path
from codex_usage.ledger_queries import (
    LedgerStatus,
    query_ledger_records,
    query_ledger_status,
    query_ledger_task_graph,
    query_ledger_transitions,
)
from codex_usage.ledger_schema import ledger_revision, open_ledger
from codex_usage.ledger_snapshot_identity import cache_writer, commit_cache_write, identify, snapshot_file
from codex_usage.parser import finalize_session_records
from codex_usage.pricing_identity import pricing_revision
from codex_usage.ledger_materialization import materialize_ledger
from codex_usage.project_economics import build_project_economics
from codex_usage.project_transitions import apply_project_transitions
from codex_usage.report_breakdown import build_report_breakdown_from_valued
from codex_usage.report_project_coverage import project_coverage_notice
from codex_usage.reporting import render_html_report


PRICING_REVISION = pricing_revision()
# Version the HTML that embeds allowance estimates along with their source.
REPORT_RENDER_REVISION = 53


@dataclass(frozen=True, slots=True)
class RenderedLedgerReport:
    html: str
    ledger_revision: int
    cache_hit: bool
    elapsed_seconds: float
    status: LedgerStatus
    speed_navigation: dict | None = None
    breakdown_navigation: dict | None = None
    allowance_navigation: dict | None = None
    report_scope: dict | None = None

    def to_dict(self) -> dict[str, object]:
        result = {
            "html": self.html,
            "ledger_revision": self.ledger_revision,
            "cache_hit": self.cache_hit,
            "elapsed_seconds": self.elapsed_seconds,
            "status": self.status.to_dict(),
            "speed_navigation": self.speed_navigation,
            "breakdown_navigation": self.breakdown_navigation,
            "allowance_navigation": self.allowance_navigation,
        }
        if self.report_scope is not None:
            result["report_scope"] = self.report_scope
        return result


@dataclass(frozen=True, slots=True)
class AgentActivityExport:
    filename: str
    csv: str
    row_count: int

    def to_dict(self) -> dict[str, object]:
        return {
            "filename": self.filename,
            "csv": self.csv,
            "row_count": self.row_count,
        }


def render_ledger_report(codex_home: Path, **kwargs) -> RenderedLedgerReport:
    from codex_usage.breakdown_reports import render_breakdown_report
    from codex_usage.dashboard_preparation_tracking import token
    path = ledger_database_path(codex_home)
    with open_ledger(path, read_only=True) as reader:
        tracked = token(reader) is not None
    if not tracked:
        # Establish tracking before the report pins its evidence snapshot.
        with open_ledger(path):
            pass
    return render_breakdown_report(codex_home, **kwargs)


def _render_base_ledger_report(
    codex_home: Path,
    *,
    range_name: str,
    start_date: str | None = None,
    end_date: str | None = None,
    project_keys: list[str] | None,
    theme: str,
    timezone_name: str | None,
    auto_transitions: bool = True,
    now: datetime | None = None,
    _snapshot: sqlite3.Connection | None = None,
    _prepared_sink: dict | None = None,
    allowance_history: str = 'eager',
) -> RenderedLedgerReport:
    started = monotonic()
    now = now or datetime.now(UTC)
    ledger_path = ledger_database_path(codex_home)
    timezone = resolve_timezone(timezone_name)
    normalized_keys = sorted({key for key in project_keys or [] if key})
    report_range = resolve_report_range(
        range_name,
        timezone,
        start_date=start_date,
        end_date=end_date,
        now=now,
    )
    with (nullcontext(_snapshot) if _snapshot is not None else open_ledger(ledger_path, read_only=True)) as connection:
        if _snapshot is None:
            connection.execute("begin")
        status = (_prepared_sink or {}).get("status") or query_ledger_status(connection, now=now)
        pace_report = cached_allowance_pace(
            connection, revision=status.revision, pricing_revision=PRICING_REVISION,
            coverage_complete=status.coverage.complete,
        )
        verified_html = pace_report is not None
        allowance_report = None
        if pace_report is None:
            verified_html = allowance_index.compatible_allowance_html(
                connection, revision=status.revision, pricing_revision=PRICING_REVISION,
                coverage_complete=status.coverage.complete,
            )
            if _prepared_sink is not None and not verified_html:
                # This reader is pinned before the repair transaction. Do not
                # resurrect another page from its unverified snapshot.
                _prepared_sink["repairing_allowance"] = True
            allowance_report = indexed_allowance_report(
                connection, ledger_path, revision=status.revision,
                pricing_revision=PRICING_REVISION, coverage_complete=status.coverage.complete,
                status=status.plan_allowance, preparation=(_prepared_sink or {}).get("quota"),
                include_history=allowance_history != 'deferred',
            )
            pace_report = allowance_report
        from codex_usage.allowance_pace import presentation_identity
        pace_report["status"] = status.plan_allowance
        status_banner = _status_banner(status)
        cache_key = _report_cache_key(
            status.revision,
            report_range.cache_identity,
            normalized_keys,
            theme,
            str(timezone),
            auto_transitions,
            pace_report["status"]["probe_status"],
            presentation_identity(pace_report, now.timestamp()),
            now.astimezone(timezone).date().isoformat() if pace_report.get("paces") else None,
            credit_freshness=(pace_report["status"].get("credits") or {}).get("freshness", "unavailable"),
            disclosure=(status_banner, status.coverage.source_state),
        )
        eager_cache_key = cache_key
        if allowance_history == 'deferred':
            cache_key += ':deferred-history-1'
        cached = _load_cached_report(connection, cache_key) if verified_html else None
        if verified_html and cached is None and allowance_history == 'deferred':
            # An already valid eager HTML fragment contains the exact current
            # figures. The companion replaces its history slot with an issued
            # invitation, avoiding a new cold preparation just to omit details.
            cached = _load_cached_report(connection, eager_cache_key)
        if cached is not None:
            # The publisher's new codec row is outside this pinned read snapshot.
            # Pass the prepared report onward even when the base HTML is reusable.
            if _prepared_sink is not None and allowance_report is not None:
                _prepared_sink['allowance'] = allowance_report
            return RenderedLedgerReport(
                html=cached,
                ledger_revision=status.revision,
                cache_hit=True,
                elapsed_seconds=monotonic() - started,
                status=status,
            )

        allowance_key = "allowance-html:" + _report_cache_key(
            status.revision, "account", [], theme, str(timezone), True,
            pace_report["status"]["probe_status"], presentation_identity(pace_report, now.timestamp()),
            now.astimezone(timezone).date().isoformat() if pace_report.get("paces") else None,
            credit_freshness=(pace_report["status"].get("credits") or {}).get("freshness", "unavailable"))
        eager_allowance_key = allowance_key
        if allowance_history == 'deferred':
            allowance_key += ':deferred-history-1'
        allowance_html = _load_cached_report(connection, allowance_key) if verified_html else None
        if verified_html and allowance_html is None and allowance_history == 'deferred':
            allowance_html = _load_cached_report(connection, eager_allowance_key)
        allowance_created = allowance_html is None
        if allowance_html is None:
            if allowance_report is None:
                allowance_report = indexed_allowance_report(
                    connection, ledger_path, revision=status.revision,
                    pricing_revision=PRICING_REVISION, coverage_complete=status.coverage.complete,
                    status=status.plan_allowance, preparation=(_prepared_sink or {}).get("quota"),
                    include_history=allowance_history != 'deferred')
            allowance_report["status"] = pace_report["status"]
            from codex_usage.report_allowance import render_allowance_section
            allowance_html = render_allowance_section(allowance_report, timezone=timezone, now=now)
        materialized = materialize_ledger(
            connection, report_range, normalized_keys, timezone, status,
            auto_transitions=auto_transitions,
            daily_activity_only=True,
        )
        project_notice = None if status.coverage.complete else project_coverage_notice(
            connection, normalized_keys, materialized.transitions, timezone,
        )
        if _capture_failed(status):
            project_notice = "Latest capture did not finish. " + (
                project_notice or "Recent activity may be missing."
            )
        from codex_usage.dashboard_preparation_tracking import token
        source_file = snapshot_file(connection)
        dependency = token(connection)
    valued = materialized.valued
    if _prepared_sink is not None:
        _prepared_sink.update(valued=valued, allowance=allowance_report)
    source_counts = materialized.source_counts
    with tempfile.TemporaryDirectory(prefix="codex-usage-report-") as directory:
        output_path = Path(directory) / "report.html"
        render_html_report(
            output_path=output_path,
            generated_at=now.astimezone(timezone),
            range_name=report_range.kind,
            range_label=report_range.display_label,
            use_period_trend=report_range.uses_period_trend,
            total=summarize_valued_records(valued),
            daily_rows=aggregate_valued_records(valued, "day", timezone),
            hourly_rows=aggregate_valued_records(valued, "hour", timezone),
            breakdown=build_report_breakdown_from_valued(valued),
            project_economics=build_project_economics(valued),
            allowance_report=allowance_report,
            allowance_html=allowance_html,
            image_report=materialized.images,
            sessions_dirs=[],
            files_scanned=int(source_counts["total"] or 0),
            files_archived=int(source_counts["archived"] or 0),
            files_retained_missing=int(source_counts["missing"] or 0),
            project_keys=normalized_keys,
            project_transitions=[transition.to_dict() for transition in materialized.transitions],
            agent_activity=materialized.activity,
            storage_snapshot=None,
            theme=theme,
            data_status_html=status_banner,
            project_coverage=project_notice,
            embedded_usage_only=True,
        )
        rendered = output_path.read_text(encoding="utf-8")
    cached_fragments = {cache_key: rendered}
    if allowance_created:
        cached_fragments[allowance_key] = allowance_html
    if source_file is not None and dependency is not None:
        _store_cached_reports(ledger_path, status.revision, cached_fragments,
                              source_file=source_file, dependency=dependency)
    return RenderedLedgerReport(
        html=rendered,
        ledger_revision=status.revision,
        cache_hit=False,
        elapsed_seconds=monotonic() - started,
        status=status,
    )


def export_agent_activity_csv(
    codex_home: Path,
    *,
    range_name: str,
    start_date: str | None,
    end_date: str | None,
    project_keys: list[str] | None,
    timezone_name: str | None,
    auto_transitions: bool = True,
) -> AgentActivityExport:
    """Build a complete CSV from a fresh ledger snapshot when explicitly asked."""
    timezone = resolve_timezone(timezone_name)
    report_range = resolve_report_range(
        range_name,
        timezone,
        start_date=start_date,
        end_date=end_date,
    )
    normalized_keys = sorted({key for key in project_keys or [] if key})
    ledger_path = ledger_database_path(codex_home)
    with open_ledger(ledger_path, read_only=True) as connection:
        connection.execute("begin")
        records = finalize_session_records(
            [query_ledger_records(connection, bounds=report_range.bounds)]
        )
        task_graph = query_ledger_task_graph(connection)
        transitions = query_ledger_transitions(connection) if auto_transitions else []
    if transitions:
        records = apply_project_transitions(records, transitions)
    records = filter_records_by_project_keys(records, normalized_keys)
    activity = build_agent_activity(records, task_graph, timezone)
    return AgentActivityExport(
        filename=_agent_activity_filename(
            report_range.start_date, report_range.end_date
        ),
        csv=agent_activity_csv(activity),
        row_count=len(activity.agent_day_rows),
    )


def _capture_failed(status: LedgerStatus) -> bool:
    return status.last_capture_outcome in ("failed", "interrupted")


def _status_banner(status: LedgerStatus) -> str:
    if status.coverage.complete and status.image_backfill.complete and not _capture_failed(status):
        return ""
    details: list[str] = []
    if _capture_failed(status):
        details.append("Latest capture did not finish. Recent activity may be missing.")
    if not status.coverage.complete:
        coverage = status.coverage
        details.append("Language totals may be incomplete. Only verified usage is included.")
        if coverage.stale_sources:
            noun = "source" if coverage.stale_sources == 1 else "sources"
            details.append(f"{coverage.stale_sources:,} {noun} could not be fully verified.")
        if coverage.pending_files:
            percentage = f"{coverage.fraction * 100:.1f}"
            if percentage != "100.0":
                details.append(f"Baseline capture is {percentage}% complete by file size.")
            details.append(f"Files pending: {coverage.pending_files:,} ({coverage.pending_bytes:,} bytes).")
    if status.coverage.history_gap_sources:
        details.append(
            f"Missing opening history in {status.coverage.history_gap_sources:,} continuation sources. "
            "Verified later usage is included; usage before the first verifiable counter is unknown."
        )
    if not status.image_backfill.complete:
        image = status.image_backfill
        pending = max(
            0, image.tasks_total - image.tasks_completed - image.tasks_unavailable
        )
        details.append(
            "Historical image coverage is incomplete: "
            f"{image.tasks_completed:,} complete, {pending:,} pending, "
            f"{image.tasks_unavailable:,} unavailable task owners across "
            f"{image.artifacts_total:,} artifacts."
        )
    return (
        '<div class="notice warning" role="status">'
        f"<strong>Incomplete ledger coverage.</strong> {html.escape(' '.join(details))}"
        "</div>"
    )


def _report_cache_key(
    revision: int,
    range_identity: str,
    project_keys: list[str],
    theme: str,
    timezone: str,
    auto_transitions: bool,
    probe_freshness: str = "unavailable",
    pace_identity: list | None = None,
    pace_local_date: str | None = None,
    *, credit_freshness: str = "unavailable",
    disclosure: tuple[str, str] | None = None,
) -> str:
    payload = json.dumps(
        {
            "ledger_revision": revision,
            "pricing_revision": PRICING_REVISION,
            "report_render_revision": REPORT_RENDER_REVISION,
            "allowance_index_revision": allowance_index.ALLOWANCE_INDEX_REVISION,
            "allowance_report_revision": allowance_index.ALLOWANCE_REPORT_REVISION,
            "probe_freshness": probe_freshness,
            "credit_freshness": credit_freshness,
            "disclosure": disclosure,
            "pace_identity": pace_identity,
            "pace_local_date": pace_local_date,
            "range": range_identity,
            "project_keys": project_keys,
            "theme": theme,
            "timezone": timezone,
            "auto_transitions": auto_transitions,
        },
        sort_keys=True,
        separators=(",", ":"),
    )
    return hashlib.sha256(payload.encode()).hexdigest()


def _agent_activity_filename(start_date: object, end_date: object) -> str:
    if start_date is None or end_date is None:
        suffix = "all-time"
    else:
        suffix = f"{start_date}_{end_date}"
    return f"codex-usage-agent-activity-{suffix}.csv"


def _load_cached_report(
    connection: sqlite3.Connection,
    cache_key: str,
) -> str | None:
    row = connection.execute(
        "select html from rendered_reports where cache_key = ?", (cache_key,)
    ).fetchone()
    return str(row["html"]) if row is not None else None


def _store_cached_reports(
    ledger_path: Path,
    revision: int,
    fragments: dict[str, str],
    *,
    source_file=None,
    dependency=None,
) -> None:
    from codex_usage.dashboard_preparation_tracking import token
    source_file = source_file or identify(ledger_path)
    with cache_writer(ledger_path, source_file) as connection:
        if (connection is None or ledger_revision(connection) != revision
                or (dependency is not None and token(connection) != dependency)):
            return
        connection.executemany(
            """
            insert or replace into rendered_reports (
                cache_key, ledger_revision, pricing_revision, created_at, html
            ) values (?, ?, ?, ?, ?)
            """,
            [(key, revision, PRICING_REVISION,
              datetime.now().astimezone().isoformat(), rendered)
             for key, rendered in fragments.items()],
        )
        connection.execute(
            """delete from rendered_reports where ledger_revision < ?
            and cache_key not like 'breakdown-issued:%' and cache_key not like 'allowance-issued:%'""", (revision,)
        )
        commit_cache_write(connection, ledger_path, source_file)
