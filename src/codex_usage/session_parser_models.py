from __future__ import annotations

import json
from dataclasses import dataclass, field
from datetime import datetime
from pathlib import Path
from typing import Any

from codex_usage.image_capture_models import (
    ImageCaptureState,
    image_capture_state_from_json,
    image_capture_state_to_json,
)
from codex_usage.models import SessionMetadata, TokenUsage
from codex_usage.session_history_models import HistoryBoundary, optional_ordinal


@dataclass(frozen=True, slots=True)
class SessionParserState:
    metadata: SessionMetadata
    root_metadata: SessionMetadata | None
    previous_usage: TokenUsage | None
    root_session_id: str
    root_session_is_fork: bool
    counted_root_fork_usage: bool
    subagent_own_activity_started: bool
    current_model: str
    current_turn_id: str
    current_effort: str
    current_mode: str
    image_capture: ImageCaptureState = ImageCaptureState()
    speed_state: dict = field(default_factory=dict)
    row_drain: dict = field(default_factory=dict)
    history_baseline_pending: bool = False
    history_boundary_digest: str = ""
    root_inline_replay_possible: bool = True
    history_dependencies: tuple[HistoryBoundary, ...] = ()
    history_gap_ordinal: int | None = None
    rebound_ordinal: int | None = None


@dataclass(frozen=True, slots=True)
class SessionParseCheckpoint:
    byte_offset: int
    next_record_index: int
    next_candidate_index: int
    source_device: int
    source_inode: int
    head_sha256: str
    boundary_sha256: str
    session_id: str
    state: SessionParserState


def parser_state_to_json(state: SessionParserState) -> str:
    return json.dumps(
        {
            "metadata": _metadata_to_dict(state.metadata),
            "root_metadata": (
                None
                if state.root_metadata is None
                else _metadata_to_dict(state.root_metadata)
            ),
            "previous_usage": (
                None
                if state.previous_usage is None
                else _token_usage_to_dict(state.previous_usage)
            ),
            "root_session_id": state.root_session_id,
            "root_session_is_fork": state.root_session_is_fork,
            "counted_root_fork_usage": state.counted_root_fork_usage,
            "subagent_own_activity_started": state.subagent_own_activity_started,
            "current_model": state.current_model,
            "current_turn_id": state.current_turn_id,
            "current_effort": state.current_effort,
            "current_mode": state.current_mode,
            "image_capture": image_capture_state_to_json(state.image_capture),
            "speed_state": state.speed_state,
            "row_drain": state.row_drain,
            "history_baseline_pending": state.history_baseline_pending,
            # Older writers reject a null digest for append and replica authority.
            "history_boundary_digest": (None if state.history_gap_ordinal is not None else state.history_boundary_digest),
            **({"history_gap_ordinal": state.history_gap_ordinal} if state.history_gap_ordinal is not None else {}),
            **({"rebound_ordinal": state.rebound_ordinal} if state.rebound_ordinal is not None else {}),
            "root_inline_replay_possible": state.root_inline_replay_possible,
            "history_dependencies": [reference.to_dict() for reference in state.history_dependencies],
        },
        separators=(",", ":"),
        sort_keys=True,
    )


def parser_state_from_json(value: str, path: Path) -> SessionParserState:
    parsed = json.loads(value)
    if not isinstance(parsed, dict):
        raise ValueError("parser checkpoint state must be an object")
    root_value = parsed.get("root_metadata")
    usage_value = parsed.get("previous_usage")
    root = None if root_value is None else _metadata_from_dict(_mapping(root_value), path)
    dependencies = _history_dependencies(parsed.get("history_dependencies", []))
    gap = parsed.get("history_gap_ordinal")
    if "history_gap_ordinal" in parsed and (
        type(gap) is not int or root is None or root.history_base is None
        or gap < root.history_base.end_ordinal_exclusive
        or parsed.get("history_boundary_digest", "") is not None
        or parsed.get("history_baseline_pending") is not False
        or dependencies != (root.history_base,)
    ):
        raise ValueError("invalid checkpoint history opening gap")
    if "history_gap_ordinal" not in parsed and parsed.get("history_boundary_digest", "") is None:
        raise ValueError("missing checkpoint history opening gap")
    rebound = parsed.get("rebound_ordinal")
    if "rebound_ordinal" in parsed and (
        type(rebound) is not int or root is None or root.history_base is None
        or rebound < root.history_base.end_ordinal_exclusive
        or (gap is not None and rebound < gap) or not isinstance(usage_value, dict)
        or parsed.get("history_baseline_pending") is not False
    ):
        raise ValueError("invalid recovered checkpoint ordinal")
    if "history_dependencies" in parsed:
        reference = root.history_base if root else None
        if (reference is None and dependencies) or (reference is not None and (not dependencies or dependencies[0] != reference)):
            raise ValueError("checkpoint history dependencies disagree with its opening boundary")
    return SessionParserState(
        metadata=_metadata_from_dict(_mapping(parsed.get("metadata")), path),
        root_metadata=root,
        previous_usage=(
            None
            if usage_value is None
            else TokenUsage.from_mapping(_mapping(usage_value))
        ),
        root_session_id=_text(parsed.get("root_session_id")),
        root_session_is_fork=bool(parsed.get("root_session_is_fork")),
        counted_root_fork_usage=bool(parsed.get("counted_root_fork_usage")),
        subagent_own_activity_started=bool(
            parsed.get("subagent_own_activity_started")
        ),
        current_model=_text(parsed.get("current_model")),
        current_turn_id=_text(parsed.get("current_turn_id")),
        current_effort=_text(parsed.get("current_effort")),
        current_mode=_text(parsed.get("current_mode")),
        image_capture=image_capture_state_from_json(parsed.get("image_capture")),
        speed_state=parsed.get("speed_state") or {},
        row_drain=parsed.get("row_drain") or {},
        history_baseline_pending=bool(parsed.get("history_baseline_pending")),
        history_boundary_digest=_text(parsed.get("history_boundary_digest")),
        root_inline_replay_possible=bool(parsed.get("root_inline_replay_possible", True)),
        history_dependencies=dependencies,
        history_gap_ordinal=gap,
        rebound_ordinal=rebound,
    )


def _metadata_to_dict(metadata: SessionMetadata) -> dict[str, object]:
    return {
        "session_id": metadata.session_id,
        "timestamp": metadata.timestamp.isoformat() if metadata.timestamp else None,
        "cwd": metadata.cwd,
        "originator": metadata.originator,
        "source": metadata.source,
        "cli_version": metadata.cli_version,
        "model_provider": metadata.model_provider,
        "forked_from_id": metadata.forked_from_id,
        "parent_thread_id": metadata.parent_thread_id,
        "memory_mode": metadata.memory_mode,
        "has_base_instructions": metadata.has_base_instructions,
        "git_repository_url": metadata.git_repository_url,
        "git_branch": metadata.git_branch,
        "git_commit_hash": metadata.git_commit_hash,
        "is_subagent": metadata.is_subagent,
        "history_mode": metadata.history_mode,
        "history_base": metadata.history_base.to_dict() if metadata.history_base else None,
        "history_ordinal": metadata.history_ordinal,
        "forked_from_ordinal_exclusive": metadata.forked_from_ordinal_exclusive,
    }


def _history_dependencies(value):
    if not isinstance(value, list) or len(value) > 32:
        raise ValueError("invalid checkpoint history dependencies")
    references = tuple(HistoryBoundary.from_mapping(item) for item in value)
    if None in references or len({reference.rollout_id.lower() for reference in references}) != len(references):
        raise ValueError("invalid checkpoint history dependencies")
    return references


def _metadata_from_dict(value: dict[str, Any], path: Path) -> SessionMetadata:
    timestamp_value = value.get("timestamp")
    timestamp = (
        datetime.fromisoformat(timestamp_value)
        if isinstance(timestamp_value, str) and timestamp_value
        else None
    )
    return SessionMetadata(
        session_id=_text(value.get("session_id")) or path.stem,
        file_path=path,
        timestamp=timestamp,
        cwd=_text(value.get("cwd")),
        originator=_text(value.get("originator")),
        source=_text(value.get("source")),
        cli_version=_text(value.get("cli_version")),
        model_provider=_text(value.get("model_provider")),
        forked_from_id=_text(value.get("forked_from_id")),
        parent_thread_id=_text(value.get("parent_thread_id")),
        memory_mode=_text(value.get("memory_mode")),
        has_base_instructions=bool(value.get("has_base_instructions")),
        git_repository_url=_text(value.get("git_repository_url")),
        git_branch=_text(value.get("git_branch")),
        git_commit_hash=_text(value.get("git_commit_hash")),
        is_subagent=bool(value.get("is_subagent")),
        history_mode=_text(value.get("history_mode")),
        history_base=HistoryBoundary.from_mapping(value.get("history_base")),
        history_ordinal=optional_ordinal(value.get("history_ordinal")),
        forked_from_ordinal_exclusive=optional_ordinal(value.get("forked_from_ordinal_exclusive")),
    )


def _token_usage_to_dict(usage: TokenUsage) -> dict[str, int]:
    return {
        "input_tokens": usage.input_tokens,
        "cached_input_tokens": usage.cached_input_tokens,
        "cache_write_input_tokens": usage.cache_write_input_tokens,
        "output_tokens": usage.output_tokens,
        "reasoning_output_tokens": usage.reasoning_output_tokens,
        "total_tokens": usage.total_tokens,
    }


def _mapping(value: object) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise ValueError("parser checkpoint field must be an object")
    return value


def _text(value: object) -> str:
    return value if isinstance(value, str) else ""
