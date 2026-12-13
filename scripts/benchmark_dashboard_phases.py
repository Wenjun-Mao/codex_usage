"""Profile disjoint local dashboard phases on a sealed ledger backup.

Supply an independent product source tree through PYTHONPATH to compare
releases. All render writes are confined to a temporary ledger clone.
"""
import argparse
from contextlib import ExitStack, contextmanager
from datetime import datetime
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import resource
import sys
import tempfile
from tempfile import TemporaryDirectory
from time import monotonic, process_time
from unittest.mock import patch

from benchmark_capture_load import copy_ledger, digest
from benchmark_collector import allowance_scope_html
from collector_benchmark_guard import audit_guard
from collector_smoke_environment import isolated_environment


@contextmanager
def observe(enabled):
    totals, stack = {}, []

    def wrap(label, function, count_inputs):
        def timed(*args, **kwargs):
            wall, cpu = monotonic(), process_time()
            frame = [0., 0.]
            stack.append(frame)
            try:
                return function(*args, **kwargs)
            finally:
                wall, cpu = monotonic() - wall, process_time() - cpu
                stack.pop()
                if stack:
                    stack[-1][0] += wall
                    stack[-1][1] += cpu
                total = totals.setdefault(label, dict(calls=0, wall=0., cpu=0.))
                total['calls'] += 1
                total['wall'] += wall - frame[0]
                total['cpu'] += cpu - frame[1]
                if count_inputs:
                    total['input_rows'] = total.get('input_rows', 0) + len(args[0])
        return timed

    with ExitStack() as patches:
        if enabled:
            from codex_usage import (
                agent_reports, allowance_calibration_evidence, allowance_index,
                allowance_preparation, allowance_queries, allowance_history_reports,
                breakdown_reports, ledger_materialization, speed_reports,
            )
            for module, name, label in (
                (agent_reports, 'render_html_report', 'base_html'),
                (agent_reports, '_store_cached_reports', 'base_cache_write'),
                (agent_reports, 'materialize_ledger', 'selected_materialization'),
                (agent_reports, 'build_project_economics', 'project_economics'),
                (agent_reports, 'indexed_allowance_report', 'allowance_index_sql_and_publish'),
                (allowance_index, '_price_missing_events', 'allowance_price_missing'),
                (allowance_index, 'encode_report', 'allowance_history_encode'),
                (allowance_index, '_build_from_costs', 'allowance_estimator_other'),
                (allowance_queries, 'load_quota_evidence', 'quota_expand'),
                (allowance_queries, '_cost_windows', 'allowance_fit_windows'),
                (allowance_calibration_evidence, 'calibration_points', 'quota_calibration'),
                (allowance_preparation.AllowancePreparation, 'pace', 'pace_preparation'),
                (allowance_history_reports, 'render_history', 'history_render'),
                (breakdown_reports, 'prepare_evidence', 'breakdown_account_evidence'),
                (breakdown_reports, 'prepare_account', 'breakdown_account_partitions'),
                (breakdown_reports, 'prepare', 'breakdown_selected'),
                (breakdown_reports, 'store', 'breakdown_publish'),
                (breakdown_reports, 'query_ledger_status', 'ledger_status'),
                (speed_reports, 'speed_aggregates', 'speed_aggregates'),
                (ledger_materialization, 'value_records', 'selected_valuation'),
                (ledger_materialization, 'query_ledger_records', 'selected_records'),
            ):
                patches.enter_context(patch.object(module, name, wrap(label, getattr(module, name), False)))
            if importlib.util.find_spec('codex_usage.allowance_pace_groups') is not None:
                from codex_usage import allowance_pace_groups
                patches.enter_context(patch.object(allowance_pace_groups, '_sort_groups',
                    wrap('pace_group_sort', allowance_pace_groups._sort_groups, True)))
            if hasattr(allowance_index, 'prepare_costs'):
                patches.enter_context(patch.object(allowance_index, 'prepare_costs',
                    wrap('ordered_usage_prefix', allowance_index.prepare_costs, False)))
        yield totals


CACHE_TABLES = (
    'rendered_reports', 'speed_html_cache', 'speed_report_cache',
    'allowance_event_costs', 'allowance_report_cache', 'allowance_window_cache',
    'history_preparation_cache',
)


def screen(root, args):
    from codex_usage.agent_paths import ledger_database_path
    from codex_usage.agent_reports import render_ledger_report
    from codex_usage.ledger_schema import open_ledger

    home = root / 'home'
    path = ledger_database_path(home)
    copy_ledger(args.ledger, path)
    environment = isolated_environment(root)
    environment.update(CODEX_HOME=str(home), TMPDIR=str(root), TMP=str(root), TEMP=str(root))
    os.environ.clear()
    os.environ.update(environment)
    tempfile.tempdir = str(root)
    guard = audit_guard(root, report=True)

    def fail_closed(event, values):
        try:
            guard(event, values)
        except PermissionError as error:
            raise RuntimeError(str(error)) from error

    sys.addaudithook(fail_closed)
    with open_ledger(path) as connection:
        if args.cache == 'empty':
            for table in CACHE_TABLES:
                connection.execute(f'DELETE FROM {table}')
            connection.commit()
        inventory = {table: connection.execute(f'SELECT count(*) FROM {table}').fetchone()[0]
                     for table in CACHE_TABLES}
    print(json.dumps(dict(cache_state=args.cache, caches=inventory)), flush=True)
    now = datetime.fromisoformat(args.now)
    if now.utcoffset() is None:
        raise ValueError('An explicit time offset is required')
    query = dict(project_keys=args.project_key, theme='auto', timezone_name=args.timezone, now=now)
    if args.custom:
        query.update(start_date=args.custom[0], end_date=args.custom[1])
    if args.capture:
        from dashboard_capture_fixture import DashboardCaptureFixture
        fixture = DashboardCaptureFixture(home, path, now, rollout_quota=args.rollout_quota)
        query['auto_transitions'] = False

        def capture(label):
            started, cpu = monotonic(), process_time()
            result = fixture.capture()
            print(json.dumps(dict(operation=label, seconds=monotonic()-started, cpu=process_time()-cpu,
                                  revision=result.status.revision, outcome=result.outcome,
                                  source_bytes_read=result.stats.source_bytes_read,
                                  files_appended=result.stats.files_appended,
                                  files_parsed=result.stats.files_parsed)), flush=True)

        capture('establish owned capture input')

    def render(label, range_name, mode='deferred', action=None):
        with observe(args.phases) as phases:
            started, cpu = monotonic(), process_time()
            result = render_ledger_report(home, range_name=range_name, allowance_history=mode,
                                          allowance_action=json.dumps(action) if action else None, **query)
            seconds, cpu = monotonic() - started, process_time() - cpu
        encoded = result.html.encode()
        normalized = allowance_scope_html(result.html, result.allowance_navigation).encode()
        allowance = dict(result.allowance_navigation or {})
        allowance.pop("scope", None)
        allowance["actions"] = [action["state"] for action in allowance.get("actions", [])]
        status = result.status.to_dict()
        # Capture completion is clocked by the fixture host. Fixed report
        # clocks and renderer inputs, including quota status, remain exact.
        if args.capture:
            status.pop("last_capture_at")
        print(json.dumps(dict(operation=label, range=range_name, seconds=seconds, cpu=cpu,
                              cache_hit=result.cache_hit, revision=result.ledger_revision,
                              html_bytes=len(encoded), html_sha256=hashlib.sha256(encoded).hexdigest(),
                              issued_scope_normalized_html=hashlib.sha256(normalized).hexdigest(),
                              navigation_sha256=digest([result.speed_navigation, result.breakdown_navigation, allowance]),
                              status_sha256=digest(status),
                              process_peak_rss_bytes=resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
                                  * (1 if sys.platform == "darwin" else 1024),
                              phases=phases)), flush=True)
        return result

    for range_name in args.ranges:
        result = render('report', range_name)
        if not args.history:
            continue
        actions = (result.allowance_navigation or {}).get('actions', [])
        if not actions:
            print(json.dumps(dict(operation='no history invitation', range=range_name)), flush=True)
            continue
        history = render('first explicit allowance history', range_name, 'requested', actions[0])
        detail = next((action for action in history.allowance_navigation['actions']
                       if action['state']['kind'] == 'periods'), None)
        if detail:
            page = render('first allowance period details', range_name, 'requested', detail)
            next_page = next((action for action in page.allowance_navigation['actions']
                              if action['state']['kind'] == 'periods'
                              and action['state']['index'] == detail['state']['index']
                              and action['state']['capture_page'] > detail['state']['capture_page']), None)
            if next_page:
                render('next allowance capture page', range_name, 'requested', next_page)
    if args.capture:
        for label in ('repeated quota reading, unchanged sources', 'usage and quota append', 'next usage and quota append'):
            if label != 'repeated quota reading, unchanged sources':
                fixture.append()
            capture(label)
            render(f'complete {args.ranges[0]} after {label}', args.ranges[0])

    if args.export:
        from codex_usage.agent_reports import export_agent_activity_csv
        options = {key: value for key, value in query.items() if key not in {'theme', 'now'}}
        options.setdefault('start_date', None)
        options.setdefault('end_date', None)
        started, cpu = monotonic(), process_time()
        export = export_agent_activity_csv(home, range_name=args.ranges[0], **options)
        print(json.dumps(dict(operation='csv export', seconds=monotonic()-started, cpu=process_time()-cpu,
                              filename=export.filename, rows=export.row_count,
                              csv_sha256=hashlib.sha256(export.csv.encode()).hexdigest())), flush=True)

    with open_ledger(path, read_only=True) as reader:
        cached = reader.execute("""select count(*), coalesce(sum(length(cast(payload as blob))),0)
            from history_preparation_cache""").fetchone()
        pace = reader.execute("""select count(*), coalesce(sum(length(cast(payload as blob))),0)
            from history_preparation_cache where slot glob 'pace-*'""").fetchone()
        page_count = reader.execute('pragma page_count').fetchone()[0]
        page_size = reader.execute('pragma page_size').fetchone()[0]
        unused = reader.execute('pragma freelist_count').fetchone()[0]
    print(json.dumps(dict(operation='settled storage', sqlite_logical_bytes=page_count*page_size,
                          sqlite_freelist_bytes=unused*page_size, sqlite_main_bytes=path.stat().st_size,
                          wal_bytes=sum(item.stat().st_size for item in path.parent.glob(path.name+'-wal')),
                          history_preparation_rows=cached[0], history_preparation_bytes=cached[1],
                          pace_rows=pace[0], pace_bytes=pace[1])), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ledger', type=Path, required=True, help='Sealed consistent backup')
    parser.add_argument('--scratch', type=Path, required=True)
    parser.add_argument('--now', required=True)
    parser.add_argument('--timezone', default='America/Toronto')
    parser.add_argument('--ranges', nargs='+', default=['today', 'today'])
    parser.add_argument('--project-key', action='append', default=[])
    parser.add_argument('--custom', nargs=2, metavar=('START', 'END'))
    parser.add_argument('--cache', choices=('saved', 'empty'), required=True)
    parser.add_argument('--capture', action='store_true')
    parser.add_argument('--rollout-quota', action='store_true', help='Include parsed and recovered quota evidence in the owned rollout')
    parser.add_argument('--export', action='store_true')
    parser.add_argument('--history', action='store_true')
    parser.add_argument('--phases', action='store_true')
    args = parser.parse_args()
    with TemporaryDirectory(dir=args.scratch, prefix='dashboard-phase-') as raw:
        screen(Path(raw), args)


if __name__ == '__main__':
    main()
