"""Recover an owned, verified continuation when only its filesystem identity moved.

An installed checkpoint already incorporates the opening counter. Never invent a
new opening or durably change the owner until the guarded append itself commits.
"""
from collections import Counter
from dataclasses import dataclass, replace
from io import BytesIO
import json
from pathlib import Path
import re

from codex_usage.checkpoint_history_contract import supports_history_resume
from codex_usage.replica_accounting_proof import digest, verified_usage_facts
from codex_usage.replica_accounting_selection import members_sql
from codex_usage.session_cache_checkpoints import load_parser_checkpoint
from codex_usage.session_cache_requests import StaleAppendCheckpointError
from codex_usage.session_files import read_session_metadata_stream
from codex_usage.session_history import PAGE_KEY_PREFIX, source_identity, validate_page_metadata
from codex_usage.session_history_gap import OPENING_GAP, verified_counter
from codex_usage.session_history_invalidation import invalidation_epoch, pending_invalidation
from codex_usage.session_parser_events import extract_model
from codex_usage.session_parser_models import SessionParseCheckpoint, parser_state_to_json
from codex_usage.session_replica_guards import ReplicaReadBudget, checkpoint_windows, prefix_width
from codex_usage.session_replica_retention import pending_aliases
from codex_usage.session_rollout_identity import rollout_identity
from codex_usage.session_usage_counters import RECOVERY_CONFLICT

GUARD_REASON = "source no longer satisfies the guarded append-only contract"
_STALE = "stale append checkpoint: " + GUARD_REASON
_CONFLICT = "stale append checkpoint: " + RECOVERY_CONFLICT


@dataclass(frozen=True, slots=True)
class CounterBoundary:
    ordinal: int
    next_model: str
    next_turn: str


@dataclass(frozen=True, slots=True)
class ContinuationRebind:
    original: SessionParseCheckpoint
    rebound: SessionParseCheckpoint
    boundary: CounterBoundary
    evidence: str
    ctime_ns: int


def _candidate(entry, cached):
    return (cached is not None and entry.file_key.startswith(PAGE_KEY_PREFIX)
            and entry.storage_state == "active" and entry.source_device and entry.source_inode
            and not cached["is_missing"] and cached["path"] == str(entry.path)
            and (cached["error"] in ("", _STALE)
                 or (cached["error"] == _CONFLICT and (cached["size_bytes"], cached["mtime_ns"])
                     != (entry.size_bytes, entry.mtime_ns)))
            and type(cached["checkpoint_offset"]) is int
            and 0 < cached["checkpoint_offset"] <= entry.size_bytes
            and str(cached["checkpoint_inode"]) != "0"
            and (str(cached["checkpoint_inode"]) != str(entry.source_inode)
                 # A restored page can regain its old inode. For same-inode
                 # repair, require both digest windows to cover every byte.
                 or (cached["error"] == _STALE and cached["checkpoint_offset"] == entry.size_bytes
                     and entry.size_bytes <= prefix_width(entry.size_bytes))))


def plan_rebinds(connection, inventory, physical_inventory, cached_rows, blocked, *, max_bytes):
    candidates = [e for e in inventory if e.file_key not in blocked
                  and _candidate(e, cached_rows.get(e.file_key))]
    if not candidates:
        return {}, 0
    physical = Counter(i.rollout_id for e in physical_inventory if (i := rollout_identity(e.path)))
    owners = Counter(i.rollout_id for row in cached_rows.values()
                     if (i := rollout_identity(Path(row["path"]))))
    budget = ReplicaReadBudget(max_bytes)
    plans = {}
    # A stable conflicting first copy must not consume every capture's only
    # proof slot. The run ID advances across collector restarts.
    if len(candidates) > 1:
        run = connection.execute("select coalesce(max(run_id), 0) from capture_runs").fetchone()[0]
        offset = run % len(candidates)
        candidates = candidates[offset:] + candidates[:offset]
    for entry in candidates:
        key = entry.file_key
        if prefix_width(cached_rows[key]["checkpoint_offset"]) > budget.remaining:
            continue
        identity = rollout_identity(entry.path)
        if (identity is None or identity.thread_id == identity.rollout_id
                or physical[identity.rollout_id] != 1 or owners[identity.rollout_id] != 1):
            continue
        try:
            prior = load_parser_checkpoint(connection, key, entry.path)
            if prior is None or not prior.source_inode or not prior.source_device:
                continue
            state = prior.state
            metadata = state.root_metadata
            if (metadata is None or metadata.history_base is None
                    or physical[metadata.history_base.rollout_id.lower()]
                    or metadata.history_mode != "paginated" or source_identity(metadata) != key
                    or state.metadata != metadata or state.root_session_id != metadata.session_id
                    or prior.session_id != metadata.session_id or state.root_inline_replay_possible
                    or state.history_baseline_pending or state.row_drain or state.previous_usage is None
                    or state.root_session_is_fork != bool(metadata.forked_from_id)
                    or any(d.rollout_id.lower() == identity.rollout_id for d in state.history_dependencies)
                    or (state.history_gap_ordinal is None
                        and not re.fullmatch("[0-9a-f]{64}", state.history_boundary_digest))):
                continue
            validate_page_metadata(metadata)
            head, tail, ctime = checkpoint_windows(entry, prior, budget)
            header = read_session_metadata_stream(entry.path, BytesIO(head), max_bytes=len(head))
            boundary = _counter_boundary(prior, tail)
            if header.metadata != metadata or boundary is None:
                continue
            evidence = _binding(connection, entry, prior, boundary)
            if evidence is None:
                continue
            rebound = replace(prior, source_device=entry.source_device, source_inode=entry.source_inode,
                              state=replace(state, rebound_ordinal=boundary.ordinal))
            plans[key] = ContinuationRebind(prior, rebound, boundary, evidence, ctime)
        except (OSError, ValueError, TypeError, KeyError, OverflowError, RecursionError):
            # Unprovable replacements stay on the normal stale/rebuild path.
            continue
    return plans, budget.bytes_read


def _counter_boundary(prior, tail):
    """Bind the previous cumulative value and the ordering of subsequent rows."""
    if not tail.endswith(b"\n"):
        return None
    lines = tail.splitlines()
    if prior.byte_offset > len(tail):
        lines = lines[1:]
    last = None
    next_ordinal = None
    next_model = next_turn = ""
    for line in reversed(lines):
        row = json.loads(line)
        if not isinstance(row, dict) or row.get("type") in ("compacted", "session_meta"):
            return None
        ordinal = row.get("ordinal")
        if (type(ordinal) is not int or ordinal <= prior.state.root_metadata.history_ordinal
                or (next_ordinal is not None and ordinal >= next_ordinal)):
            return None
        last = last or ordinal
        next_ordinal = ordinal
        payload = row.get("payload")
        # The next turn may have started before the last checkpoint without
        # recording usage yet. Reproduce the most recent change in the tail.
        if isinstance(payload, dict):
            if row.get("type") == "turn_context":
                next_model = next_model or extract_model(payload)
                next_turn = next_turn or str(payload.get("turn_id") or "")
            if row.get("type") == "event_msg" and payload.get("type") == "task_started":
                next_turn = next_turn or str(payload.get("turn_id") or "")
        if (row.get("type") != "event_msg" or not isinstance(payload, dict)
                or payload.get("type") != "token_count"):
            continue
        info = payload.get("info")
        if not isinstance(info, dict) or info.get("total_token_usage") is None:
            continue
        if (prior.state.history_gap_ordinal not in (None, ordinal)
                or verified_counter(info["total_token_usage"]) != prior.state.previous_usage
                or (prior.state.rebound_ordinal or 0) > last):
            return None
        return CounterBoundary(last, next_model, next_turn)
    return None


def _binding(connection, entry, prior, boundary):
    key = entry.file_key
    if (pending_invalidation(connection, key) or not supports_history_resume(connection, key)
            or pending_aliases(connection).get(key)
            or connection.execute(f"select 1 where ? in ({members_sql()})", (key,)).fetchone()):
        return None
    row = connection.execute("""select f.parsed_at, f.session_id, f.error, p.state_json,
            s.source_id, s.source_device, s.source_inode, s.stale_reason, u.model, u.turn_id
        from files f join parser_checkpoints p using(file_key)
        join usage_records u on u.file_key=f.file_key and u.record_index=p.next_record_index-1
        join ledger_sources s on s.source_key=f.file_key and s.path=f.path
        where f.file_key=? and f.path=? and not f.is_missing and not s.is_missing""",
        (key, str(entry.path))).fetchone()
    if (row is None or row["session_id"] != prior.session_id or row["error"] not in ("", _STALE, _CONFLICT)
            or row["stale_reason"] not in ("", _STALE, _CONFLICT, OPENING_GAP)
            or (row["stale_reason"] == OPENING_GAP and prior.state.history_gap_ordinal is None)
            or (boundary.next_model or row["model"]) != prior.state.current_model
            or (boundary.next_turn or row["turn_id"]) != prior.state.current_turn_id
            or (int(row["source_device"]), int(row["source_inode"])) != (
                prior.source_device, prior.source_inode)
            or digest(json.loads(row["state_json"])) != digest(json.loads(parser_state_to_json(prior.state)))):
        return None
    cached, normalized, generation = verified_usage_facts(connection, key, prior)
    if generation is None or generation["status"] != "trusted":
        return None
    return digest((tuple(row), tuple(generation), invalidation_epoch(connection, key), cached, normalized))


def check_rebind(connection, entry, expected, plan):
    """Fence the pre-parse evidence in the same transaction that appends the suffix."""
    try:
        binding = _binding(connection, entry, plan.original, plan.boundary)
        current = entry.path.stat()
    except (OSError, ValueError, TypeError, KeyError, OverflowError) as error:
        raise StaleAppendCheckpointError("continuation evidence unavailable before commit") from error
    if (expected != plan.rebound or binding != plan.evidence
            or (current.st_dev, current.st_ino, current.st_size, current.st_mtime_ns, current.st_ctime_ns)
            != (entry.source_device, entry.source_inode, entry.size_bytes, entry.mtime_ns, plan.ctime_ns)):
        raise StaleAppendCheckpointError("continuation evidence changed before commit")
    return plan.original
