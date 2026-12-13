"""The same normal-agent proof used for frozen package acceptance."""
import sys

import pytest

from release_tooling_support import load_tool


def test_real_source_agent_replays_the_packaged_wal_contract():
    smoke = load_tool('packaged_wal_smoke')
    evidence = smoke.run_acceptance([sys.executable, '-m', 'codex_usage.agent_main'])
    assert evidence['contract'] == 'collector-wal-http-v1'
    assert evidence['restarted']['outcome'] == 'partial'
    assert evidence['completed']['outcome'] == 'reclaimed'
    assert evidence['records_equal'] and evidence['source_unchanged']


def test_observer_does_not_open_status_reader_before_physical_reclaim(tmp_path, monkeypatch):
    smoke = load_tool('packaged_wal_smoke')
    path = tmp_path / 'ledger.db'
    wal = path.with_name('ledger.db-wal')
    wal.write_bytes(b'reader-blocked frames')
    times = iter([100.0, 100.1, 100.2, 100.3])
    monkeypatch.setattr(smoke, 'monotonic', lambda: next(times))
    monkeypatch.setattr(smoke, 'sleep', lambda _: wal.write_bytes(b''))

    class Client:
        def _request(self, descriptor, method, route):
            assert wal.stat().st_size == 0
            assert (descriptor, method, route) == ('descriptor', 'GET', '/v1/status')
            return {'storage_maintenance': {'last_result': {'outcome': 'reclaimed'}}}

    assert smoke._last(smoke._wait_for_reclaim(Client(), 'descriptor', path))['outcome'] == 'reclaimed'


def test_reclaim_timeout_never_opens_status_reader_while_wal_remains(tmp_path, monkeypatch):
    smoke = load_tool('packaged_wal_smoke')
    path = tmp_path / 'ledger.db'
    path.with_name('ledger.db-wal').write_bytes(b'frames')
    times = iter([100.0, 100.1, 130.0])
    monkeypatch.setattr(smoke, 'monotonic', lambda: next(times))
    monkeypatch.setattr(smoke, 'sleep', lambda _: None)
    with pytest.raises(RuntimeError, match='6 bytes remain'):
        smoke._wait_for_reclaim(None, 'descriptor', path)
