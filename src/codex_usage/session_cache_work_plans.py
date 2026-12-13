"""Schedule bounded parsing separately from cache ownership transactions."""
import os
from dataclasses import replace
from itertools import batched

from codex_usage.parallel.usage import UsageParseRequest
from codex_usage.session_cache_requests import eligible_append_checkpoint
from codex_usage.session_continuation_rebind import GUARD_REASON
from codex_usage.session_history_invalidation import pending_invalidation
from codex_usage.session_history import PAGE_KEY_PREFIX
from codex_usage.session_rollout_identity import rollout_identity


def prepare_requests(connection, parse_entries, cached_rows, *, rebuilt,
                     max_parse_bytes, max_total_parse_bytes, defer_full_fallback,
                     preferred_paths, blocked_sources, allow_missing_history=False,
                     rebindings=None):
    plans = []
    preferred = {_normalized_path(path) for path in preferred_paths}
    for ordinal, entry in parse_entries:
        cached = cached_rows.get(entry.file_key)
        checkpoint = eligible_append_checkpoint(connection, entry, cached, rebuilt=rebuilt)
        reason = blocked_sources.get(entry.file_key, "")
        if pending_invalidation(connection, entry.file_key):
            reason = "history_dependency_changed"
        if not reason and rebindings and entry.file_key in rebindings:
            checkpoint = rebindings[entry.file_key].rebound
        missing_checkpoint = cached is None or cached["checkpoint_offset"] is None
        page = rollout_identity(entry.path) if allow_missing_history and missing_checkpoint else None
        continuation = page is not None and page.thread_id != page.rollout_id
        retained = continuation and _trusted_page(connection, entry, page)
        if not reason and defer_full_fallback and checkpoint is None:
            if retained or (not rebuilt and not missing_checkpoint):
                reason = GUARD_REASON
        request = UsageParseRequest(ordinal=ordinal, file_key=entry.file_key,
            path=entry.path, size_bytes=entry.size_bytes, mtime_ns=entry.mtime_ns,
            checkpoint=checkpoint, max_bytes=max_parse_bytes,
            defer_full_fallback=defer_full_fallback, deferred_full_parse_reason=reason,
            allow_missing_history=continuation and not reason and not retained)
        plans.append((_request_priority(request, cached,
            preferred=_normalized_path(entry.path) in preferred), request))
    return apply_total_parse_budget(plans, max_total_parse_bytes=max_total_parse_bytes,
                                    max_parse_bytes=max_parse_bytes)


def commit_batches(connection, requests, rebindings, size):
    """Publish changed owners before parsing work that may depend on them."""
    if not rebindings:
        yield from batched(requests, size)
        return

    # Saved history dependencies include all ancestors. Publish independent
    # replacements at the same depth together, before normal append groups.
    layers = {}
    ordinary = []
    for request in requests:
        plan = rebindings.get(request.file_key)
        if plan is None:
            ordinary.append(request)
        else:
            depth = len(plan.original.state.history_dependencies)
            layers.setdefault(depth, []).append(request)
    for layer in [*(layers[d] for d in sorted(layers)), ordinary]:
        for batch in batched(layer, size):
            yield tuple(
                replace(r, deferred_full_parse_reason="history_dependency_changed")
                if not r.deferred_full_parse_reason and pending_invalidation(connection, r.file_key)
                else r for r in batch
            )


def _request_priority(request, cached, *, preferred):
    if request.deferred_full_parse_reason:
        work_kind = 0
    elif (request.checkpoint is not None and cached is not None
            and int(cached["size_bytes"]) < request.size_bytes):
        work_kind = 1
    elif cached is None:
        work_kind = 2
    else:
        work_kind = 3
    parsed_at = str(cached["parsed_at"] or "") if cached is not None else ""
    return (0 if preferred else 1, work_kind, parsed_at, request.estimated_bytes, request.ordinal)


def apply_total_parse_budget(request_plans, *, max_total_parse_bytes, max_parse_bytes):
    if max_total_parse_bytes is None:
        return [request for _, request in request_plans]
    if max_total_parse_bytes < 1:
        raise ValueError("max_total_parse_bytes must be at least one")
    remaining = max_total_parse_bytes
    selected = []
    for _, request in sorted(request_plans, key=lambda item: item[0]):
        if request.deferred_full_parse_reason:
            selected.append(request)
            continue
        if remaining <= 0:
            continue
        request_limit = remaining
        if max_parse_bytes is not None:
            request_limit = min(request_limit, max_parse_bytes)
        request_limit = max(1, request_limit)
        selected.append(replace(request, max_bytes=request_limit))
        remaining -= min(request.estimated_bytes, request_limit)
    return selected


def _normalized_path(path):
    return os.path.normcase(os.path.abspath(os.path.expanduser(str(path))))


def _trusted_page(connection, entry, identity):
    return connection.execute("""select 1 from ledger_sources s
        join ledger_generations g using(source_id)
        where (s.source_key in (?,?) or s.path=?) and g.status='trusted' limit 1""",
        (entry.file_key, PAGE_KEY_PREFIX+identity.rollout_id, str(entry.path))).fetchone() is not None
