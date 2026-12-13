"""Bounded history frames over cached allowance reports; no evidence preparation."""
import re

from codex_usage.allowance_history_navigation import (
    DEFAULT_STATE, RECEIPT_PREFIX, digest, issued_receipt, issued_state, navigation,
)
from codex_usage.allowance_index import _revisions, _decode_cached_report
from codex_usage.allowance_history_overview import OVERVIEW_SUFFIX, decode_overview


def context_identity(status, kwargs, report_range, path):
    from codex_usage.agent_reports import PRICING_REVISION, REPORT_RENDER_REVISION
    return digest([str(path.resolve()), status.revision, _revisions(PRICING_REVISION), REPORT_RENDER_REVISION,
                   status.coverage.complete, status.plan_allowance["active_buckets"],
                   status.plan_allowance["probe_status"], kwargs["theme"], kwargs["timezone_name"],
                   report_range.cache_identity, sorted(set(kwargs["project_keys"] or [])),
                   kwargs.get("auto_transitions", True)])


def prepare_state(connection, payload, context, *, selection_context=None):
    from codex_usage.breakdown_reports import load
    return issued_state(connection, payload, context, load, selection_context=selection_context) if payload is not None else dict(DEFAULT_STATE)


def render_history(connection, base_html, context, state, status, timezone, sink, writes, *,
                   selection_context=None, requested=False):
    from codex_usage.agent_reports import PRICING_REVISION
    from codex_usage.breakdown_reports import load
    from codex_usage.report_allowance_history import period_history
    scope = digest([context, state])
    key = "allowance-page:" + scope
    cached = None if sink.get("repairing_allowance") else load(connection, key)
    if cached is None:
        report = sink.get("allowance")
        if report is None:
            _, revision = _revisions(PRICING_REVISION)
            if not state["kind"]:
                overview = connection.execute("""select report_json from allowance_report_cache
                    where ledger_revision=? and pricing_revision=? and coverage_complete=?""",
                    (status.revision, revision + OVERVIEW_SUFFIX, int(status.coverage.complete))).fetchone()
                if overview is not None:
                    try:
                        report = decode_overview(overview[0])
                        nav = navigation(report, context, state)
                        section = period_history(report, timezone, nav=nav)
                        cached = dict(section=section, navigation=nav)
                    except (ValueError, TypeError, KeyError, IndexError, OverflowError):
                        # Optional projection corruption is a miss. Exact cached
                        # history remains authoritative and is validated normally.
                        report = None
        if report is None:
            row = connection.execute("""select report_json from allowance_report_cache
                where ledger_revision=? and pricing_revision=? and coverage_complete=?""",
                (status.revision, revision, int(status.coverage.complete))).fetchone()
            if row is None:
                # Empty quota histories have no indexed cache row.
                if connection.execute("select 1 from quota_observations limit 1").fetchone():
                    raise ValueError("Cached allowance history unavailable; no evidence reconstruction during navigation")
                report = dict(windows=[], display_history=dict(captures=[], periods=[], uncertain=[],
                                                              cross_boundary_fit_indices=[]))
            else:
                report = _decode_cached_report(row[0])
        if cached is None:
            nav = navigation(report, context, state)
            section = period_history(report, timezone, nav=nav)
            cached = dict(section=section, navigation=nav)
        writes[key] = cached
    nav = cached["navigation"]
    writes[RECEIPT_PREFIX + scope] = issued_receipt(nav, context)
    if selection_context is not None:
        writes[RECEIPT_PREFIX + scope]['selection_context'] = selection_context
    # Only the history slot changes; headline, pace, prices and chart state stay owned by their renderers.
    rendered = re.sub(r"<!-- allowance-history:start -->.*?<!-- allowance-history:end -->",
                      lambda _: "<!-- allowance-history:start -->" + cached["section"] + "<!-- allowance-history:end -->",
                      base_html, count=1, flags=re.DOTALL)
    if state != DEFAULT_STATE or requested:
        rendered = rendered.replace('<details class="allowance-history-panel"><summary>Allowance history</summary>',
                                    '<details class="allowance-history-panel" open><summary>Allowance history</summary>', 1)
    return rendered, nav, key not in writes
