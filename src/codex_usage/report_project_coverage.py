"""Describe unresolved source coverage without assigning unobserved usage."""
import json
import re

from codex_usage.aggregation import filter_records_by_project_keys
from codex_usage.ledger_record_materialization import row_to_usage_record
from codex_usage.parser import parse_timestamp
from codex_usage.project_transitions import apply_project_transitions
from codex_usage.session_history_gap import OPENING_GAP


# Use one indexed, verified event per affected source, independent of the date
# range. Neither the file's mtime nor its last event dates the missing activity.
_LAST_VERIFIED = """
    select e.*, s.path file_path, s.is_missing, m.model_key, p.project_key, p.label project_label,
           c.project_aliases_json, c.cwd, c.repository_url, c.git_branch, c.effort,
           c.collaboration_mode, s.stale_reason = ? and s.size_bytes <= g.captured_size opening_only
    from ledger_sources s
    left join ledger_generations g on g.source_id=s.source_id and g.status='trusted'
    left join ledger_usage_events e on e.generation_id=g.generation_id
        and e.source_record_index=g.record_count-1
    left join ledger_models m on m.model_id=e.model_id
    left join ledger_contexts c on c.context_id=e.context_id
    left join ledger_projects p on p.project_id=c.project_id
    where (s.is_missing=0 and (s.is_stale or s.size_bytes>coalesce(g.captured_size,0)))
       or (s.is_missing=1 and g.generation_id is not null and (s.is_stale or s.size_bytes>g.captured_size))
"""


def _displayable(anchor):
    label = anchor.project_label
    return (label and label not in ("unknown", anchor.session_id, anchor.parent_thread_id)
            and len(label) <= 96 and label.isprintable()
            and not re.search(r"[/\\]|[0-9a-fA-F]{8}-(?:[0-9a-fA-F]{4}-){3}[0-9a-fA-F]{12}", label))


def _summarize(latest, *, dated=True):
    # A project may have many missing rollouts. Give each label one slot,
    # prioritizing the most recently verified activity, not the alphabet.
    shown = sorted(latest, key=lambda x: (-latest[x].toordinal(), x.casefold(), x))
    more = f" and {len(shown) - 6} more" if len(shown) > 6 else ""
    return ", ".join(f"{x} ({latest[x]})" if dated else x for x in shown[:6]) + more


def _anchor(row):
    # A malformed, out-of-range context must not break a valid selection.
    if row["event_id"] is None or not row["project_key"] or not row["project_label"]:
        return None
    try:
        aliases = json.loads(row["project_aliases_json"])
        if not isinstance(aliases, list) or not all(isinstance(a, str) for a in aliases):
            return None
        if parse_timestamp(row["timestamp"]) is None:
            return None
        return row_to_usage_record(row)
    except (ValueError, TypeError, OSError, OverflowError, RecursionError):
        return None


def project_coverage_notice(connection, project_keys, transitions, timezone):
    """Only name projects attested by a trusted event and allowed by this filter."""
    pending, missing_opening, missing_file = [], [], []
    unnamed = 0
    for row in connection.execute(_LAST_VERIFIED, (OPENING_GAP,)):
        record = _anchor(row)
        if record is None:
            unnamed += 1
            continue
        group = missing_file if row["is_missing"] else missing_opening if row["opening_only"] else pending
        group.append(record)

    def latest_entries(records):
        nonlocal unnamed
        latest = {}
        resolved = apply_project_transitions(records, transitions)
        for anchor in filter_records_by_project_keys(resolved, project_keys):
            if not _displayable(anchor):
                unnamed += 1
                continue
            local_date = anchor.timestamp.astimezone(timezone).date()
            label = anchor.project_label
            latest[label] = max(local_date, latest.get(label, local_date))
        return latest

    details = []
    if affected := latest_entries(pending):
        details.append(f"Last verified entries in pending files: {_summarize(affected)}.")
    if openings := latest_entries(missing_opening):
        details.append(f"Missing opening history: {_summarize(openings, dated=False)}. "
                       "Verified later usage is included.")
    if retained := latest_entries(missing_file):
        if len(retained) > 6:
            details.append(f"Missing files affect retained history for {len(retained):,} project labels.")
        else:
            details.append(f"Last verified entries in retained histories with missing files: {_summarize(retained)}.")
    if unnamed:
        noun = "history has" if unnamed == 1 else "histories have"
        details.append(f"Across all projects, {unnamed:,} incomplete {noun} no verified project label.")
    if details:
        details.append("Usage may be incomplete. The dates of any missing usage are unknown.")
    return " ".join(details)
