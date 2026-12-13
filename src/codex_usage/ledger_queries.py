from __future__ import annotations

import hashlib
import json
import sqlite3
from dataclasses import dataclass, field
from datetime import datetime
from pathlib import Path

from codex_usage.allowance_queries import allowance_status
from codex_usage.aggregation import RangeBounds
from codex_usage.agent_activity import LedgerTask
from codex_usage.ledger_schema import ledger_revision, open_ledger
from codex_usage.image_models import (
    ImageEvidenceConfidence,
    ImageEvidenceSource,
    ImageModelEvidence,
    ImageOperation,
    ImageOperationKind,
    ImageOutcome,
    ImageUsage,
)
from codex_usage.image_backfill import IMAGE_BACKFILL_STATE_KEY
from codex_usage.models import UsageRecord
from codex_usage.ledger_record_materialization import RecordMetadata, row_to_usage_record as _row_to_usage_record
from codex_usage.parser import parse_timestamp
from codex_usage.project_transitions import ProjectTransition
from codex_usage.speed_recovery import speed_status
from codex_usage.ledger_usage_ranges import usage_union_clause
from codex_usage.session_history_gap import OPENING_GAP


@dataclass(frozen=True, slots=True)
class LedgerCoverage:
    total_sources: int
    captured_sources: int
    stale_sources: int
    pending_files: int
    pending_bytes: int
    total_bytes: int
    captured_bytes: int
    history_gap_sources: int = 0
    source_state: str = ""

    @property
    def complete(self) -> bool:
        return (
            self.total_sources == self.captured_sources
            and self.stale_sources == 0
            and self.pending_files == 0
            and self.history_gap_sources == 0
        )

    @property
    def fraction(self) -> float:
        if self.total_bytes <= 0:
            return 1.0 if self.complete else 0.0
        return min(1.0, self.captured_bytes / self.total_bytes)

    def to_dict(self) -> dict[str, object]:
        return {
            "complete": self.complete,
            "fraction": self.fraction,
            "total_sources": self.total_sources,
            "captured_sources": self.captured_sources,
            "stale_sources": self.stale_sources,
            "pending_files": self.pending_files,
            "pending_bytes": self.pending_bytes,
            "total_bytes": self.total_bytes,
            "captured_bytes": self.captured_bytes,
            "history_gap_sources": self.history_gap_sources,
        }


@dataclass(frozen=True, slots=True)
class ImageBackfillCoverage:
    status: str = "pending"
    artifacts_total: int = 0
    tasks_total: int = 0
    tasks_completed: int = 0
    tasks_unavailable: int = 0

    @property
    def complete(self) -> bool:
        return self.status == "complete"

    def to_dict(self) -> dict[str, object]:
        return {
            "status": self.status,
            "complete": self.complete,
            "artifacts_total": self.artifacts_total,
            "tasks_total": self.tasks_total,
            "tasks_completed": self.tasks_completed,
            "tasks_unavailable": self.tasks_unavailable,
            "pending_tasks": max(
                0,
                self.tasks_total - self.tasks_completed - self.tasks_unavailable,
            ),
        }


@dataclass(frozen=True, slots=True)
class LedgerStatus:
    revision: int
    last_capture_at: str
    last_capture_outcome: str
    last_capture_error: str
    coverage: LedgerCoverage
    image_backfill: ImageBackfillCoverage = ImageBackfillCoverage()
    plan_allowance: dict = field(default_factory=dict)
    speed: dict = field(default_factory=dict)

    def to_dict(self) -> dict[str, object]:
        return {
            "ledger_revision": self.revision,
            "last_capture_at": self.last_capture_at,
            "last_capture_outcome": self.last_capture_outcome,
            "last_capture_error": self.last_capture_error,
            "coverage": {**self.coverage.to_dict(), **(
                {"source_state": self.coverage.source_state} if self.coverage.source_state else {}
            )},
            "image_backfill": self.image_backfill.to_dict(),
            "plan_allowance": self.plan_allowance,
            "speed": self.speed,
        }


def load_ledger_records(
    ledger_path: Path,
    *,
    bounds: RangeBounds | None = None,
    project_keys: list[str] | None = None,
) -> list[UsageRecord]:
    with open_ledger(ledger_path, read_only=True) as connection:
        return query_ledger_records(
            connection,
            bounds=bounds,
            project_keys=project_keys,
        )


def query_ledger_records(
    connection: sqlite3.Connection,
    *,
    bounds: RangeBounds | None = None,
    project_keys: list[str] | None = None,
    bounds_union: list[RangeBounds] | None = None,
) -> list[UsageRecord]:
    clauses = ["ledger_generations.status = 'trusted'"]
    parameters: list[object] = []
    if bounds is not None and bounds.start_us is not None:
        clauses.append("ledger_usage_events.timestamp_us >= ?")
        parameters.append(bounds.start_us)
    if bounds is not None and bounds.end_us is not None:
        clauses.append("ledger_usage_events.timestamp_us < ?")
        parameters.append(bounds.end_us)
    if bounds_union is not None:
        union_clause, union_parameters = usage_union_clause(bounds_union)
        clauses.append(union_clause)
        parameters.extend(union_parameters)
    query = f"""
        select ledger_usage_events.*, ledger_models.model_key,
               ledger_projects.project_key, ledger_projects.label as project_label,
               ledger_contexts.project_aliases_json, ledger_contexts.cwd,
               ledger_contexts.repository_url, ledger_contexts.git_branch,
               ledger_contexts.effort, ledger_contexts.collaboration_mode,
               ledger_sources.path as file_path
        from ledger_usage_events
        join ledger_generations using (generation_id)
        join ledger_sources using (source_id)
        join ledger_models using (model_id)
        join ledger_contexts using (context_id)
        join ledger_projects on ledger_projects.project_id = ledger_contexts.project_id
        where {" and ".join(clauses)}
        order by ledger_sources.source_key, ledger_usage_events.source_record_index
    """
    selected = {key for key in project_keys or [] if key}
    metadata = RecordMetadata()
    records = [_row_to_usage_record(row, metadata) for row in connection.execute(query, parameters)]
    if not selected:
        return records
    return [
        record
        for record in records
        if record.project_key in selected
        or selected.intersection(record.project_aliases)
    ]


def load_ledger_transitions(ledger_path: Path) -> list[ProjectTransition]:
    with open_ledger(ledger_path, read_only=True) as connection:
        return query_ledger_transitions(connection)


def query_ledger_transitions(
    connection: sqlite3.Connection,
) -> list[ProjectTransition]:
    rows = connection.execute(
        """
        select * from ledger_transitions
        order by effective_from, source_key, target_key
        """
    ).fetchall()
    transitions: list[ProjectTransition] = []
    for row in rows:
        effective_from = parse_timestamp(row["effective_from"])
        if effective_from is None:
            continue
        transitions.append(
            ProjectTransition(
                source_key=str(row["source_key"]),
                source_label=str(row["source_label"]),
                target_key=str(row["target_key"]),
                target_label=str(row["target_label"]),
                effective_from=effective_from,
                confidence=int(row["confidence"]),
                evidence=tuple(json.loads(row["evidence_json"] or "[]")),
                thread_ids=tuple(json.loads(row["task_ids_json"] or "[]")),
            )
        )
    return transitions


def query_ledger_task_graph(connection: sqlite3.Connection) -> dict[str, LedgerTask]:
    """Read durable task metadata for ledger-only agent attribution."""
    rows = connection.execute(
        """
        select task_id, parent_task_id, usage_role, title
        from ledger_tasks
        """
    ).fetchall()
    return {
        str(row["task_id"]): LedgerTask(
            task_id=str(row["task_id"]),
            parent_task_id=str(row["parent_task_id"]),
            usage_role=str(row["usage_role"]),
            title=str(row["title"]),
        )
        for row in rows
    }


def load_ledger_status(ledger_path: Path) -> LedgerStatus:
    with open_ledger(ledger_path, read_only=True) as connection:
        return query_ledger_status(connection)


def query_ledger_status(connection: sqlite3.Connection, *, now: datetime | None = None) -> LedgerStatus:
    coverage = _coverage(connection)
    capture = connection.execute(
        """
        select completed_at, outcome, error from capture_runs
        where completed_at is not null order by run_id desc limit 1
        """
    ).fetchone()
    return LedgerStatus(
        revision=ledger_revision(connection),
        last_capture_at=str(capture["completed_at"] or "") if capture else "",
        last_capture_outcome=str(capture["outcome"]) if capture else "never",
        last_capture_error=str(capture["error"] or "") if capture else "",
        coverage=coverage,
        image_backfill=_image_backfill_coverage(connection),
        plan_allowance=allowance_status(connection, now=now),
        speed=speed_status(connection),
    )


def _image_backfill_coverage(connection: sqlite3.Connection) -> ImageBackfillCoverage:
    row = connection.execute(
        "select value from ledger_meta where key = ?",
        (IMAGE_BACKFILL_STATE_KEY,),
    ).fetchone()
    if row is None:
        return ImageBackfillCoverage()
    try:
        value = json.loads(str(row["value"]))
    except (TypeError, ValueError):
        return ImageBackfillCoverage(status="partial")
    if not isinstance(value, dict):
        return ImageBackfillCoverage(status="partial")
    completed = value.get("completed")
    unavailable = value.get("unavailable")
    return ImageBackfillCoverage(
        status=str(value.get("status") or "partial"),
        artifacts_total=int(value.get("artifacts_total") or 0),
        tasks_total=int(value.get("tasks_total") or 0),
        tasks_completed=len(completed) if isinstance(completed, list) else 0,
        tasks_unavailable=len(unavailable) if isinstance(unavailable, dict) else 0,
    )


def load_ledger_image_operations(
    ledger_path: Path,
    *,
    bounds: RangeBounds | None = None,
    project_keys: list[str] | None = None,
) -> list[ImageOperation]:
    with open_ledger(ledger_path, read_only=True) as connection:
        return query_ledger_image_operations(
            connection,
            bounds=bounds,
            project_keys=project_keys,
        )


def query_ledger_image_operations(
    connection: sqlite3.Connection,
    *,
    bounds: RangeBounds | None = None,
    project_keys: list[str] | None = None,
) -> list[ImageOperation]:
    clauses = ["ledger_generations.status = 'trusted'"]
    parameters: list[object] = []
    if bounds is not None and bounds.start_us is not None:
        clauses.append("ledger_image_events.timestamp_us >= ?")
        parameters.append(bounds.start_us)
    if bounds is not None and bounds.end_us is not None:
        clauses.append("ledger_image_events.timestamp_us < ?")
        parameters.append(bounds.end_us)
    rows = connection.execute(
        f"""
        select ledger_image_events.*, ledger_projects.project_key,
               ledger_projects.label as project_label
        from ledger_image_events
        join ledger_generations using (generation_id)
        join ledger_projects using (project_id)
        where {" and ".join(clauses)}
        order by ledger_image_events.timestamp_us, ledger_image_events.image_event_id
        """,
        parameters,
    ).fetchall()
    selected = {key for key in project_keys or [] if key}
    operations = [_row_to_image_operation(row) for row in rows]
    return (
        operations
        if not selected
        else [
            operation for operation in operations if operation.project_key in selected
        ]
    )


def load_projects(ledger_path: Path) -> list[dict[str, object]]:
    with open_ledger(ledger_path, read_only=True) as connection:
        rows = connection.execute(
            """
            select ledger_projects.project_key, ledger_projects.label,
                   ledger_projects.aliases_json, count(distinct ledger_tasks.task_id) task_count
            from ledger_projects
            left join ledger_tasks using (project_id)
            group by ledger_projects.project_id
            order by lower(ledger_projects.label), ledger_projects.project_key
            """
        ).fetchall()
    return [
        {
            "project_key": str(row["project_key"]),
            "project_label": str(row["label"]),
            "project_aliases": json.loads(row["aliases_json"] or "[]"),
            "task_count": int(row["task_count"]),
        }
        for row in rows
    ]


def load_tasks(
    ledger_path: Path,
    *,
    project_key: str | None = None,
) -> list[dict[str, object]]:
    clause = "where ledger_projects.project_key = ?" if project_key else ""
    parameters = (project_key,) if project_key else ()
    with open_ledger(ledger_path, read_only=True) as connection:
        rows = connection.execute(
            f"""
            select ledger_tasks.*, ledger_projects.project_key,
                   ledger_projects.label as project_label
            from ledger_tasks
            left join ledger_projects using (project_id)
            {clause}
            order by ledger_tasks.last_seen_at desc, ledger_tasks.task_id
            """,
            parameters,
        ).fetchall()
    return [dict(row) for row in rows]


def _row_to_image_operation(row: sqlite3.Row) -> ImageOperation:
    evidence_values = json.loads(str(row["evidence_json"]) or "[]")
    usage_values = json.loads(str(row["usage_json"]) or "{}")
    evidence = tuple(
        ImageModelEvidence(
            str(item["raw_identity"]),
            ImageEvidenceSource(str(item["source"])),
            ImageEvidenceConfidence(str(item["confidence"])),
            str(item.get("version") or ""),
        )
        for item in evidence_values
        if isinstance(item, dict)
    )
    return ImageOperation(
        source_generation=int(row["generation_id"]),
        tool_call_id=str(row["tool_call_id"]),
        timestamp_us=int(row["timestamp_us"]),
        task_id=str(row["task_id"]),
        root_task_id=str(row["root_task_id"]),
        usage_role=str(row["usage_role"]),
        turn_id=str(row["turn_id"]),
        project_key=str(row["project_key"]),
        project_label=str(row["project_label"]),
        kind=ImageOperationKind(str(row["kind"])),
        outcome=ImageOutcome(str(row["outcome"])),
        output_count=int(row["output_count"]),
        output_width=(
            None if row["output_width"] is None else int(row["output_width"])
        ),
        output_height=(
            None if row["output_height"] is None else int(row["output_height"])
        ),
        output_format=str(row["output_format"]),
        quality=str(row["quality"]),
        evidence=evidence,
        usage=ImageUsage(
            text_input_tokens=_optional_int(usage_values.get("text_input_tokens")),
            cached_text_input_tokens=_optional_int(
                usage_values.get("cached_text_input_tokens")
            ),
            text_output_tokens=_optional_int(usage_values.get("text_output_tokens")),
            image_input_tokens=_optional_int(usage_values.get("image_input_tokens")),
            cached_image_input_tokens=_optional_int(
                usage_values.get("cached_image_input_tokens")
            ),
            image_output_tokens=_optional_int(usage_values.get("image_output_tokens")),
            total_tokens=_optional_int(usage_values.get("total_tokens")),
        ),
    )


def _optional_int(value: object) -> int | None:
    return int(value) if value is not None else None


def _coverage(connection: sqlite3.Connection) -> LedgerCoverage:
    row = connection.execute(
        """
        select count(*) as total_sources,
               group_concat(case when ledger_sources.is_stale or
                   coalesce(ledger_generations.captured_size,0) < ledger_sources.size_bytes
                   then printf('%d:%d:%d:%d:%d',ledger_sources.source_id,ledger_sources.is_missing,
                       ledger_sources.stale_reason=?,ledger_generations.generation_id,
                       ledger_sources.size_bytes>coalesce(ledger_generations.captured_size,0)) end) disclosure,
               sum(case when ledger_generations.generation_id is not null then 1 else 0 end) captured_sources,
               sum(ledger_sources.is_stale or (ledger_sources.is_missing=1 and
                   ledger_generations.captured_size < ledger_sources.size_bytes)) stale_sources,
               sum(case when ledger_sources.stale_reason = ? or
                    (case when json_valid(p.state_json)
                          then json_type(p.state_json,'$.history_gap_ordinal')='integer' end)
                    then 1 else 0 end) history_gap_sources,
               sum(case when ledger_sources.is_missing = 0 and
                    coalesce(ledger_generations.captured_size, 0) < ledger_sources.size_bytes
                    then 1 else 0 end) pending_files,
               sum(case when ledger_sources.is_missing = 0 then
                    max(0, ledger_sources.size_bytes - coalesce(ledger_generations.captured_size, 0))
                    else 0 end) pending_bytes,
               sum(case when ledger_sources.is_missing = 0 then ledger_sources.size_bytes else 0 end) total_bytes,
               sum(case when ledger_sources.is_missing = 0 then
                    min(ledger_sources.size_bytes, coalesce(ledger_generations.captured_size, 0))
                    else 0 end) captured_bytes
        from ledger_sources
        left join ledger_generations on ledger_generations.source_id = ledger_sources.source_id
          and ledger_generations.status = 'trusted'
        left join parser_checkpoints p on p.file_key = ledger_sources.source_key
        where not (ledger_sources.is_missing = 1 and not exists (
            select 1 from ledger_generations retained where retained.source_id=ledger_sources.source_id
              and retained.status in ('trusted', 'staging')))
        """, (OPENING_GAP, OPENING_GAP)
    ).fetchone()
    # Preflight can invalidate an opening without changing the revision or
    # aggregate counts. Bind only numeric source states, never paths or errors.
    states = row["disclosure"]
    state = hashlib.sha256(",".join(sorted(states.split(","))).encode()).hexdigest() if states else ""
    return LedgerCoverage(
        total_sources=int(row["total_sources"] or 0),
        captured_sources=int(row["captured_sources"] or 0),
        stale_sources=int(row["stale_sources"] or 0),
        pending_files=int(row["pending_files"] or 0),
        pending_bytes=int(row["pending_bytes"] or 0),
        total_bytes=int(row["total_bytes"] or 0),
        captured_bytes=int(row["captured_bytes"] or 0),
        history_gap_sources=int(row["history_gap_sources"] or 0),
        source_state=state,
    )
