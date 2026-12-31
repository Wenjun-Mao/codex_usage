"""Nonempty-WAL cleanup through the real disposable collector on either target."""
from contextlib import closing
import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess
import tempfile
from time import monotonic, sleep

from verification.retained import ledger_database_path, read_ledger, retained
from observed_speed_fixture import write_source
from collector_smoke_environment import verify_synthetic_probe

WAIT_SECONDS = 30


def _wait(client, descriptor, predicate, *, deadline=None):
    if deadline is None:
        deadline = monotonic() + WAIT_SECONDS
    status = None
    while monotonic() < deadline:
        status = client._request(descriptor, 'GET', '/v1/status')
        if predicate(status):
            return status
        sleep(.02)
    raise RuntimeError(f'Packaged maintenance did not make expected progress: {status}')


def _last(status):
    return status['storage_maintenance']['last_result'] or {}


def _wal_size(wal):
    try:
        return wal.stat().st_size
    except FileNotFoundError:
        return 0


def _wait_for_reclaim(client, descriptor, path):
    # /v1/status opens a ledger reader. Observe physical WAL size passively
    # until SQLite has completed TRUNCATE, then obtain the collector's proof.
    deadline = monotonic() + WAIT_SECONDS
    wal = path.with_name(path.name + '-wal')
    while monotonic() < deadline:
        if _wal_size(wal) == 0:
            return _wait(client, descriptor, lambda status: _last(status).get('outcome') == 'reclaimed',
                         deadline=deadline)
        sleep(.02)
    raise RuntimeError(f'Packaged maintenance did not clear the WAL: {_wal_size(wal)} bytes remain')


def run_acceptance(executable):
    from collector_smoke_native import native_environment as build_environment, running
    command = [str(executable)] if isinstance(executable, (str, Path)) else list(executable)
    with tempfile.TemporaryDirectory(prefix='collector-wal-') as raw:
        root = Path(raw).resolve()
        home = root / 'home'
        source = write_source(home, count=30, cwd=str(root / 'project'))
        source_hash = hashlib.sha256(source.read_bytes()).hexdigest()
        settings = root / 'settings.json'
        settings.write_text(json.dumps({'schema_version': 1, 'codex_home': str(home),
            'capture_interval_minutes': None, 'background_capture': False,
            'daily_update_checks': False, 'onboarding_complete': True,
            'timezone': 'UTC', 'theme': 'night', 'auto_project_transitions': False}))
        environment = build_environment(root, home)
        runtime = json.loads(subprocess.check_output([*command, '--sqlite-runtime'],
            env=environment, cwd=root, text=True, timeout=30))
        with running(command, settings, home, root, environment):
            pass
        path = ledger_database_path(home)
        with closing(sqlite3.connect(path)) as db:
            before = retained(db)
            assert before, 'fixture must contain retained usage'
            db.execute('create table synthetic_wal_smoke(value blob)')
            db.commit()
        keeper, blocker = sqlite3.connect(path), sqlite3.connect(path)
        try:
            keeper.execute('pragma wal_autocheckpoint=0')
            keeper.execute('pragma wal_checkpoint(TRUNCATE)')
            blocker.execute('begin')
            blocker.execute('select count(*) from synthetic_wal_smoke').fetchone()
            keeper.execute('insert into synthetic_wal_smoke values (zeroblob(1048576))')
            keeper.commit()
            with running(command, settings, home, root, environment) as (client, descriptor):
                first = _wait(client, descriptor, lambda s: _last(s).get('outcome') == 'partial')
                assert first['storage_maintenance']['reclaim_pending']
            # The previous process exits while reclaim remains reader-blocked.
            with running(command, settings, home, root, environment) as (client, descriptor):
                restarted = _wait(client, descriptor, lambda s: _last(s).get('outcome') == 'partial')
                assert _last(restarted)['log_frames'] > _last(restarted)['checkpointed_frames']
                keeper.setconfig(sqlite3.SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, True)
                blocker.close()
                keeper.close()
                completed = _wait_for_reclaim(client, descriptor, path)
                assert _last(completed)['wal_before'] > 0
                assert _last(completed)['wal_after'] == 0
                assert not completed['storage_maintenance']['reclaim_pending']
                report = client._request(descriptor, 'GET', '/v1/report?range=all&theme=night')
                assert 'Codex Usage Report' in report['html']
                export = client._request(descriptor, 'GET', '/v1/agent-activity?range=all')
                assert export['csv'] and export['row_count'] > 0
                with read_ledger(path) as db:
                    assert retained(db) == before
                    assert db.execute('select length(value) from synthetic_wal_smoke').fetchone()[0] == 1048576
                    assert db.execute('pragma integrity_check').fetchone()[0] == 'ok'
            assert hashlib.sha256(source.read_bytes()).hexdigest() == source_hash
            probe = verify_synthetic_probe(root, expected_runs=3)
            return {'contract': 'collector-wal-http-v1', 'runtime': runtime, **probe,
                'blocked': _last(first), 'restarted': _last(restarted),
                'completed': _last(completed), 'records_equal': True,
                'source_unchanged': True, 'integrity': 'ok'}
        finally:
            blocker.close()
            keeper.close()
