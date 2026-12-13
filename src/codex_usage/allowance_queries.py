"""Ledger-only account-wide status and estimates, independent of report filters."""
import json
import math
import zlib
from bisect import bisect_right
from datetime import UTC, datetime

from codex_usage.allowance_estimation import allowance_fit_points, estimate_window
from codex_usage.allowance_credits import credit_history, credit_status
from codex_usage.allowance_costs import allowance_cost_components
from codex_usage.allowance_models import QuotaObservation
from codex_usage.allowance_windows import segment_windows


_VALID_ESTIMATE_CONFIDENCE = {"High", "Medium", "Low/provisional"}
_SOURCE_LABELS = {"live": "Live probe", "parsed": "Task snapshot", "recovered": "Recovered task snapshot"}


def _has_valid_priced_estimate(window):
    estimate = window["estimate"]
    value = estimate.get("value")
    return (
        window.get("fully_priced", True)
        and estimate.get("confidence") in _VALID_ESTIMATE_CONFIDENCE
        and isinstance(value, (int, float))
        and not isinstance(value, bool)
        and math.isfinite(value)
        and value > 0
    )


def _series_key(window):
    return (window["limit_id"], window.get("plan") or "", window["duration_minutes"])


def allowance_history(windows):
    """Return valid priced estimates newest first, across all distinct series."""
    return [window for window in reversed(windows) if _has_valid_priced_estimate(window)]


def allowance_highlights(windows):
    """Select the latest valid fit, or the newest earlier fit in its exact series."""
    qualified = [w for w in windows if w["completed"] and w["estimate"]["confidence"] in {"High", "Medium"}]
    latest = windows[-1] if windows else None
    if latest is None or _has_valid_priced_estimate(latest):
        return qualified, latest
    series = _series_key(latest)
    headline = next(
        (window for window in reversed(windows[:-1])
         if _series_key(window) == series and _has_valid_priced_estimate(window)),
        None,
    )
    return qualified, headline


def allowance_status(connection, *, now=None):
    read = connection.execute("select * from quota_reads order by read_id desc limit 1").fetchone()
    recovered = connection.execute("""select count(*) total,
        sum(r.status = 'complete' and r.size_bytes = s.size_bytes and r.mtime_ns = s.mtime_ns and r.source_device = s.source_device and r.source_inode = s.source_inode) complete,
        sum(r.status = 'unavailable' and r.size_bytes = s.size_bytes and r.mtime_ns = s.mtime_ns and r.source_device = s.source_device and r.source_inode = s.source_inode) unavailable
        from ledger_sources s left join quota_recovery r using(source_key)""").fetchone()
    observed_read = connection.execute("""
        select r.* from quota_reads r where exists (
            select 1 from quota_provenance p where p.source_key = 'read:' || r.read_id
            and p.provenance = 'live') order by r.read_id desc limit 1
    """).fetchone()
    buckets = []
    if observed_read:
        buckets = [dict(row) for row in connection.execute("""
            select o.timestamp, o.limit_id, o.slot, o.plan, o.used_percent,
                   o.duration_minutes, o.resets_at, o.reset_credits
            from quota_observations o join quota_provenance p using(observation_key)
            where p.source_key = ? and p.provenance = 'live'
            order by limit_id, duration_minutes, p.rowid
        """, (f"read:{observed_read['read_id']}",))]
    stamp = observed_read["timestamp"] if observed_read else ""
    age = max(0, ((now or datetime.now(UTC)) - datetime.fromisoformat(stamp)).total_seconds()) if stamp else None
    complete = int(recovered["complete"] or 0)
    unavailable = int(recovered["unavailable"] or 0)
    return {
        "plan": (read["plan"] or (observed_read["plan"] if observed_read else "")) if read else "", "active_buckets": buckets,
        "last_probe_at": read["timestamp"] if read else "", "last_observed_at": stamp, "probe_age_seconds": age,
        "probe_status": ("unavailable" if not buckets else "stale" if age > 3600 or read["read_id"] != observed_read["read_id"] else
                         "partial" if read["diagnostics"] else "fresh"),
        "diagnostics": read["diagnostics"] if read else "not_captured",
        "lifetime_tokens": read["lifetime_tokens"] if read else None,
        "credits": credit_status(connection, latest_read_id=read["read_id"] if read else None, now=now),
        "recovery": {"total": recovered["total"], "complete": complete,
                     "unavailable": unavailable, "pending": max(0, recovered["total"] - complete - unavailable)},
    }


def build_allowance_report(connection, *, coverage_complete=True, status=None, preparation=None, include_history=True):
    from codex_usage.aggregation import value_records
    from codex_usage.ledger_queries import query_ledger_records
    from codex_usage.allowance_preparation import AllowancePreparation
    preparation = preparation or AllowancePreparation(connection, reuse_history=False)

    if connection.execute("select 1 from quota_observations limit 1").fetchone() is None:
        return _build_from_costs(connection, (), coverage_complete=coverage_complete,
                                 status=status, preparation=preparation, include_history=include_history)
    valued = sorted(value_records(query_ledger_records(connection)), key=lambda v: v.record.timestamp)
    return _build_from_costs(connection, (
        (item.record.timestamp.timestamp(), *allowance_cost_components(
            item.summary.cost, model=item.record.model, at=item.record.timestamp,
            total_tokens=item.record.usage.total_tokens,
        )) for item in valued
    ), coverage_complete=coverage_complete, status=status, preparation=preparation, include_history=include_history)


def _build_from_costs(connection, priced_events, *, coverage_complete=True, status=None, preparation=None,
                      window_cache=None, include_history=True, cost_prefix=None, window_capture_indices=None):
    """Keep the full estimator and indexed estimator on the same window path."""
    from codex_usage.allowance_preparation import AllowancePreparation
    status = allowance_status(connection) if status is None else status
    preparation = preparation or AllowancePreparation(connection)
    credits = credit_history(connection)
    points, provenance, live_points = preparation.raw
    from codex_usage.allowance_pace import fit_paces
    anchors = [QuotaObservation(**{key: bucket[key] for key in QuotaObservation.__dataclass_fields__})
               for bucket in status["active_buckets"]]
    prepared = preparation.pace({(p.limit_id, p.duration_minutes) for p in anchors}) if anchors else None
    paces = [fit_paces(prepared, anchor) for anchor in anchors]
    from codex_usage.allowance_display_history import display_history
    if not points:
        if not include_history:
            from codex_usage.allowance_on_demand import current_projection
            return current_projection(dict(status=status, credits=credits, paces=paces, windows=[],
                                           qualified=[], headline=None, headline_previous=False, history=[]))
        return {"status": status, "credits": credits, "paces": paces, "windows": [], "qualified": [], "headline": None,
                "headline_previous": False, "history": [],
                "display_history": display_history(points, provenance, [], anchors, live_points=live_points)}
    from codex_usage.allowance_cost_pace import CostPrefix, PaceReferences, calibrated_paces
    if cost_prefix is None:
        times, costs, unpriced = [], [0.0], [0]
        for timestamp, cost, unpriced_tokens in priced_events:
            times.append(timestamp)
            costs.append(costs[-1] + cost)
            unpriced.append(unpriced[-1] + unpriced_tokens)
        cost_prefix = CostPrefix(times, costs, unpriced)
    prefix = cost_prefix
    fit_points = preparation.calibration_points
    directory = preparation.captures if include_history else None
    if include_history and window_capture_indices is None:
        window_capture_indices = {}
    windows = _cost_windows(fit_points, provenance, prefix.times, prefix.costs, prefix.unpriced, coverage_complete,
                            cache=window_cache, captures=directory, window_capture_indices=window_capture_indices,
                            references_only=not include_history)
    references = {}
    latest_evidence = max((datetime.fromisoformat(w["end"]).timestamp() for w in windows), default=0)
    for index, anchor in enumerate(anchors):
        origin = datetime.fromisoformat(anchor.timestamp).timestamp()
        if origin not in references:
            # Future recovered evidence must not resolve identities or fit a
            # reference for this captured origin. Normal snapshots reuse fits.
            available = windows
            if latest_evidence > origin:
                causal = [p for p in fit_points if p.timestamp_seconds <= origin]
                available = _cost_windows(causal, provenance, prefix.times, prefix.costs, prefix.unpriced, coverage_complete,
                                          cache=window_cache, scope=origin, references_only=True)
            references[origin] = PaceReferences(available)
        paces[index] = calibrated_paces(prepared, anchor, paces[index], prefix, references[origin],
                                        coverage_complete=coverage_complete)
    qualified, headline = allowance_highlights(windows)
    latest = windows[-1] if windows else None
    if not include_history:
        from codex_usage.allowance_on_demand import current_projection
        return current_projection(dict(status=status, credits=credits, paces=paces, windows=windows,
            qualified=qualified, headline=headline, headline_previous=headline is not None and headline is not latest,
            history=allowance_history(windows)))
    history = display_history(points, provenance, windows, anchors, live_points=live_points,
                              directory=directory, window_capture_indices=window_capture_indices,
                              cache=preparation.history_cache if window_cache is not None else None)
    from codex_usage.allowance_reset_economics import reset_history
    return {
        "status": status, "credits": credits, "paces": paces, "windows": windows,
        "qualified": qualified, "headline": headline,
        "headline_previous": headline is not None and headline is not latest,
        "history": allowance_history(windows),
        "display_history": history,
        "reset_history": reset_history(history, live_points, anchors, windows, prefix,
                                       coverage_complete=coverage_complete, points=directory.ordered,
                                       window_capture_indices=window_capture_indices),
    }


def _cost_windows(points, provenance, times, costs, unpriced, coverage_complete, *, cache=None,
                  scope="full", references_only=False, captures=None, window_capture_indices=None):
    """Preserve the monetary estimator; optionally prepare a causal prefix."""
    windows = []
    for window in segment_windows(points):
        def build():
            stamps = [datetime.fromisoformat(p.timestamp).timestamp() for p in window.points]
            indices = [bisect_right(times, stamp) for stamp in stamps]
            cumulative = [costs[i] - costs[indices[0]] for i in indices]
            unknown = [unpriced[i] - unpriced[indices[0]] for i in indices]
            return _fit_window(window, cumulative, unknown, coverage_complete), min(stamps), max(stamps)
        fitted = cache.result(window, scope, build) if cache else build()[0]
        summary = _window_summary(window, fitted, coverage_complete)
        if not references_only:
            if captures is None:
                summary["points"] = [dict(p.to_dict(), provenance=", ".join(sorted(provenance[p])))
                                     for p in window.points]
            else:
                summary["points"], indices = captures.export_window(window.points)
                if window_capture_indices is not None:
                    # Key by summary so the references follow its final sort.
                    window_capture_indices[id(summary)] = indices
        windows.append(summary)
    windows.sort(key=lambda w: w["end"])
    return windows


def _fit_window(window, cumulative, unpriced, coverage_complete):
    fit_points = allowance_fit_points(window)
    fully_priced = not fit_points or unpriced[len(fit_points) - 1] == 0
    estimate = estimate_window(window, cumulative,
        fully_priced=fully_priced, coverage_complete=coverage_complete)
    return {
        "estimate": estimate.to_dict(), "fully_priced": fully_priced,
        "fit_end": fit_points[-1].timestamp if fit_points else None,
        "excluded_observations": len(window.points) - len(fit_points),
    }


def _window_summary(window, fitted, coverage_complete):
    first = window.points[0]
    return {
        "limit_id": first.limit_id, "plan": window.identity_plan, "duration_minutes": first.duration_minutes,
        "start": first.timestamp, "end": window.points[-1].timestamp,
        "completed": window.completed, "closure": window.closure,
        "reported_full_at": window.reported_full_at,
        "corrections": window.corrections, **fitted, "coverage_complete": coverage_complete,
    }


def load_quota_evidence(connection):
    """Load raw, timestamp-expanded quota evidence once for both analytics paths."""
    from os import environ

    fields = tuple(QuotaObservation.__dataclass_fields__)
    projection = f"""{', '.join('o.' + field for field in fields)}, o.timestamps_blob,
            (select json_group_array(distinct provenance) from quota_provenance p
             where p.observation_key = o.observation_key) origins"""
    width = len(fields)

    def merge(rows):
        points = []
        provenance = {}
        live_points = set()
        origin_labels = {}
        merged_labels = {}
        for row in rows:
            point = QuotaObservation(*row[:width])
            blob, encoded = row[width], row[width + 1] or "[]"
            times = json.loads(zlib.decompress(blob)) if blob else [point.timestamp]
            if encoded not in origin_labels:
                # Origin combinations repeat across history; decode each once
                # per snapshot, independently of the observation/timestamp.
                origins = json.loads(encoded)
                sources = frozenset(_SOURCE_LABELS.get(origin, "Unknown source") for origin in origins)
                origin_labels[encoded] = (sources or frozenset({"Unknown source"}), "live" in origins)
            sources, is_live = origin_labels[encoded]
            for stamp in times:
                selected = point if stamp == point.timestamp else QuotaObservation(
                    stamp, point.limit_id, point.slot, point.plan, point.used_percent,
                    point.duration_minutes, point.resets_at, point.reset_credits)
                points.append(selected)
                if is_live:
                    live_points.add(selected)
                previous = provenance.get(selected)
                if previous is None:
                    provenance[selected] = sources
                elif previous != sources:
                    pair = (previous, sources)
                    if pair not in merged_labels:
                        merged_labels[pair] = previous | sources
                    provenance[selected] = merged_labels[pair]
        return points, provenance, live_points

    mode = environ.get("CODEX_USAGE_QUOTA_PREFIX", "1")
    if mode in {"1", "exact"} and fields == (
        "timestamp", "limit_id", "slot", "plan", "used_percent", "duration_minutes", "resets_at", "reset_credits",
    ):
        from codex_usage.allowance_plain_prefix import read
        result = read(connection, f"""select {projection}, o.rowid from quota_observations o
                      {{scan}} {{where}} order by o.timestamp, o.rowid""", merge, allow_journal=mode == "1")
        if result is not None:
            return result
    return merge(connection.execute(
        f"""select {projection} from quota_observations o order by o.timestamp, o.rowid"""
    ).fetchall())
