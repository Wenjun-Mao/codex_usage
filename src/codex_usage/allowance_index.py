"""Disposable ledger-derived cost index for account-wide allowance reports."""
import json
import sqlite3

from codex_usage.allowance_queries import _build_from_costs, build_allowance_report
from codex_usage.allowance_costs import allowance_cost_components
from codex_usage.allowance_ordered_costs import prepare_costs, read_publication, remember
from codex_usage import allowance_usage_continuity as continuity
from codex_usage.allowance_report_codec import REPORT_CACHE_FORMAT_REVISION, decode_report, encode_report
from codex_usage.allowance_history_overview import OVERVIEW_SUFFIX, encode_overview
from codex_usage.ledger_schema import ledger_revision
from codex_usage.ledger_snapshot_identity import cache_writer, commit_cache_write, snapshot_file
from codex_usage.models import TokenUsage
from codex_usage.parser import parse_timestamp
from codex_usage.pricing import estimate_cost

ALLOWANCE_INDEX_REVISION = 2
# Legacy publishers can consume dirty fits before an independent usage
# receipt exists. Isolate their fits and reports from the verified namespace.
ALLOWANCE_REPORT_REVISION = 13
_OLDER_REPORT_CACHE_FORMATS = (1, 2)


def indexed_allowance_report(snapshot, ledger_path, *, revision, pricing_revision,
                             coverage_complete, status=None, preparation=None, include_history=True):
    owned = not snapshot.in_transaction
    if owned:
        snapshot.execute("begin")
    try:
        return _indexed_allowance_report(snapshot, ledger_path, revision=revision,
            pricing_revision=pricing_revision, coverage_complete=coverage_complete,
            status=status, preparation=preparation, include_history=include_history)
    finally:
        if owned:
            snapshot.rollback()


def _indexed_allowance_report(snapshot, ledger_path, *, revision, pricing_revision,
                              coverage_complete, status=None, preparation=None, include_history=True):
    """Use a revision-pinned result or build it from priced trusted events.

    A simultaneous capture may advance the writer beyond the caller's read
    snapshot. In that case the snapshot's full estimator is the safe fallback.
    """
    pricing_revision, report_revision = _revisions(pricing_revision)
    from codex_usage.allowance_on_demand import DEFERRED_SUFFIX, decode_deferred, encode_deferred
    cache_revision = report_revision if include_history else report_revision + DEFERRED_SUFFIX
    status = _status(snapshot) if status is None else status
    if snapshot.execute("select 1 from quota_observations limit 1").fetchone() is None:
        return _build_from_costs(snapshot, (), coverage_complete=coverage_complete,
                                 status=status, preparation=preparation, include_history=include_history)
    key = (revision, cache_revision, int(coverage_complete))
    try:
        cached = snapshot.execute("""select report_json from allowance_report_cache
            where ledger_revision = ? and pricing_revision = ? and coverage_complete = ?""", key).fetchone()
    except sqlite3.OperationalError as error:
        if "no such table: allowance_report_cache" not in str(error):
            raise
        # A read-only report can precede the next capture's schema migration.
        return build_allowance_report(snapshot, coverage_complete=coverage_complete,
                                      status=status, preparation=preparation, include_history=include_history)
    if cached and _verified_pace(snapshot, revision, report_revision, coverage_complete) is not None:
        try:
            report = _decode_cached_report(cached[0]) if include_history else decode_deferred(cached[0])
        except (ValueError, TypeError, KeyError, IndexError, OverflowError):
            pass  # Disposable corruption is a miss; rebuild under the same snapshot fence.
        else:
            report["status"] = status
            return report
    from codex_usage.allowance_window_cache import WindowCalculationCache
    from codex_usage.dashboard_preparation_tracking import token
    from codex_usage.allowance_preparation import AllowancePreparation
    preparation = preparation or AllowancePreparation(snapshot)
    dependency = token(snapshot)
    calculations = WindowCalculationCache(snapshot, pricing_revision, report_revision, coverage_complete)
    established = snapshot.execute("""select 1 from sqlite_master where
        name glob 'allowance_window_*' or name glob 'allowance_windows_*' limit 1""").fetchone()
    trust_prices = calculations.trusted or not established
    previous = read_publication(snapshot, pricing_revision)
    tracked_usage, receipt = continuity.read(snapshot)
    dirty = calculations.dirty.get("usage")
    verified = (calculations.trusted and receipt is not None
                and receipt.verifies(previous.get("usage_continuity"), calculations.dirty, dependency))
    if verified:
        calculations.verify_quota(previous["usage_continuity"][3], dependency[2])
    else:
        calculations.trusted = False
        if tracked_usage or "usage_continuity" in previous:
            # A missing or shortened dirty span cannot preserve stale prices.
            # An older publisher that ran without any usage mutation can
            # leave event prices intact despite replacing the report receipt.
            trust_prices = trust_prices and receipt is not None and receipt.clean() and dirty is None
    prefix, pending, publication, full_replay = prepare_costs(snapshot, ledger_path, dependency,
        pricing_revision, report_revision, _price_missing_events, trust_prices=trust_prices,
        verified_publication=previous.get("ordered_costs") if verified else None, usage_dirty=dirty)
    window_capture_indices = {} if include_history else None
    report = _build_from_costs(snapshot, (), coverage_complete=coverage_complete, status=status,
        preparation=preparation, window_cache=calculations, include_history=include_history, cost_prefix=prefix,
        window_capture_indices=window_capture_indices)
    payload = (encode_report(report, window_capture_indices=window_capture_indices)
               if include_history else encode_deferred(report))
    overview = encode_overview(report) if include_history else None
    pace = {"paces": report.get("paces", []),
            "ordered_costs": publication.marker if publication is not None else None}
    source = snapshot_file(snapshot)
    with cache_writer(ledger_path, source) as writer:
        if writer is None:
            return report
        if dependency is None or ledger_revision(writer) != revision or token(writer) != dependency:
            writer.rollback()
            return report
        _discard_unverified_siblings(writer, revision, report_revision, coverage_complete)
        calculations.finish(writer)
        if preparation is not None:
            preparation.history_cache.finish(writer)
        if full_replay:
            writer.execute("delete from allowance_event_costs where pricing_revision != ?", (pricing_revision,))
        writer.executemany("insert or replace into allowance_event_costs values (?,?,?,?)", pending)
        writer.execute("""insert or replace into allowance_report_cache values (?,?,?,?)""",
                       (*key, payload))
        pace["usage_continuity"] = continuity.publish(writer)
        writer.execute("""insert or replace into allowance_report_cache values (?,?,?,?)""",
                       (revision, report_revision + ":pace-state", int(coverage_complete),
                        json.dumps(pace)))
        if overview is not None:
            writer.execute("insert or replace into allowance_report_cache values (?,?,?,?)",
                           (revision, report_revision + OVERVIEW_SUFFIX, int(coverage_complete), overview))
        writer.execute("""delete from allowance_report_cache where ledger_revision != ?
                       or pricing_revision not in (?, ?, ?, ?)""",
                       (revision, report_revision, report_revision + ":pace-state", report_revision + OVERVIEW_SUFFIX,
                        report_revision + DEFERRED_SUFFIX))
        if not commit_cache_write(writer, ledger_path, source):
            return report
    remember(publication)
    report["status"] = status
    return report


def _discard_unverified_siblings(writer, revision, report_revision, coverage_complete):
    # Publishing a fresh proof must not authorize an old sibling (another
    # theme, range or history mode). A concurrent repair may have won already.
    if _verified_pace(writer, revision, report_revision, coverage_complete) is not None:
        return
    if _compatible_codec(writer, revision, report_revision, coverage_complete):
        return
    writer.execute("delete from allowance_report_cache where ledger_revision=?", (revision,))
    writer.execute("""delete from rendered_reports where ledger_revision=?
        and cache_key not glob 'breakdown*' and cache_key not glob 'allowance-issued:*'""", (revision,))


def _revisions(pricing_revision):
    pricing = f"{pricing_revision}:allowance-index-{ALLOWANCE_INDEX_REVISION}"
    return pricing, f"{pricing}:report-{ALLOWANCE_REPORT_REVISION}:cache-format-{REPORT_CACHE_FORMAT_REVISION}"


def cached_allowance_pace(snapshot, *, revision, pricing_revision, coverage_complete):
    """Read compact clock state without touching the historical report payload.

    Both cache rows are written atomically under the same revision/coverage key.
    A missing state row is a cold lookup, never permission to reuse old HTML.
    """
    if snapshot.execute("select 1 from quota_observations limit 1").fetchone() is None:
        return {"paces": []}
    _, report_revision = _revisions(pricing_revision)
    return _verified_pace(snapshot, revision, report_revision, coverage_complete)


def _verified_pace(snapshot, revision, report_revision, coverage_complete):
    try:
        row = snapshot.execute("""select report_json from allowance_report_cache
            where ledger_revision = ? and pricing_revision = ? and coverage_complete = ?""",
            (revision, report_revision + ":pace-state", int(coverage_complete))).fetchone()
    except sqlite3.OperationalError as error:
        if "no such table: allowance_report_cache" not in str(error):
            raise
        return None
    return _pace_with_current_receipt(snapshot, row[0]) if row else None


def compatible_allowance_html(snapshot, *, revision, pricing_revision, coverage_complete):
    """Verify presentation authority from a known prior storage encoding.

    The caller still prepares history under the current codec. An invalid
    current row or conflicting publications cannot fall back to older proof.
    """
    _, current = _revisions(pricing_revision)
    return _compatible_codec(snapshot, revision, current, coverage_complete)


def _compatible_codec(snapshot, revision, current, coverage_complete):
    namespace, _, _ = current.rpartition(":cache-format-")
    older = [f"{namespace}:cache-format-{version}:pace-state" for version in _OLDER_REPORT_CACHE_FORMATS
             if version < REPORT_CACHE_FORMAT_REVISION]
    if not older:
        return False
    keys = (*older, current + ":pace-state")
    placeholders = ",".join("?" for _ in keys)
    try:
        rows = snapshot.execute(f"""select pricing_revision, report_json from allowance_report_cache
            where ledger_revision=? and coverage_complete=? and pricing_revision in ({placeholders})
            limit 2""", (revision, int(coverage_complete), *keys)).fetchall()
    except sqlite3.OperationalError as error:
        if "no such table: allowance_report_cache" not in str(error):
            raise
        return False
    return len(rows) == 1 and rows[0][0] in older and _pace_with_current_receipt(snapshot, rows[0][1]) is not None


def _pace_with_current_receipt(snapshot, payload):
    if not isinstance(payload, str):
        return None
    try:
        pace = _decode_cached_pace(payload)
    except (ValueError, TypeError):
        return None
    if not isinstance(pace, dict) or not isinstance(pace.get("paces"), list):
        return None
    from codex_usage.dashboard_preparation_tracking import token
    _, receipt = continuity.read(snapshot)
    return pace if receipt is not None and receipt.current(pace.get("usage_continuity"), token(snapshot)) else None


def _decode_cached_report(payload):
    """Keep derived-cache decoding inspectable separately from evidence loading."""
    report = decode_report(payload)
    if 'history_deferred' in report:
        raise ValueError('Deferred allowance result cannot satisfy an eager consumer')
    return report


def _decode_cached_pace(payload):
    """Decode only compact state; historical decoding has a separate boundary."""
    return json.loads(payload)


def _status(connection):
    from codex_usage.allowance_queries import allowance_status
    return allowance_status(connection)


def _price_missing_events(connection, pricing_revision, *, trust_cache=True, start_us=None):
    bounds = "and e.timestamp_us >= ?" if start_us is not None else ""
    parameters = (pricing_revision, not trust_cache)
    if start_us is not None:
        parameters += (start_us,)
    rows = connection.execute(f"""
        select e.event_id, e.timestamp, e.input_tokens, e.cached_input_tokens,
               e.cache_write_input_tokens, e.output_tokens,
               e.reasoning_output_tokens, e.total_tokens, m.model_key
        from ledger_usage_events e
        join ledger_generations g using(generation_id)
        join ledger_models m using(model_id)
        left join allowance_event_costs c on c.event_id=e.event_id and c.pricing_revision=?
        where g.status = 'trusted' and (c.event_id is null or ?) {bounds}
    """, parameters)
    values = []
    for row in rows:
        usage = TokenUsage(
            input_tokens=row[2], cached_input_tokens=row[3],
            cache_write_input_tokens=row[4], output_tokens=row[5],
            reasoning_output_tokens=row[6], total_tokens=row[7],
        )
        at = parse_timestamp(row[1])
        cost = estimate_cost(usage, row[8], at=at)
        values.append((row[0], pricing_revision, *allowance_cost_components(
            cost, model=row[8], at=at, total_tokens=usage.total_tokens,
        )))
    return values
