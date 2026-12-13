"""Reader-backed capture screen using one owned rollout and synthetic quota."""
from datetime import timedelta
from unittest.mock import patch

from observed_speed_fixture import append_rows, response, write_source


class DashboardCaptureFixture:
    def __init__(self, home, path, now, *, rollout_quota=False):
        from codex_usage.ledger_schema import open_ledger

        self.home = home
        self.first_at = now - timedelta(seconds=60) if rollout_quota else now - timedelta(minutes=10)
        self.now = now
        self.index = 0
        self.rollout_quota = rollout_quota
        self.reset = int((now + timedelta(days=4)).timestamp())
        # Registered historical paths are maintained during recovery even when
        # discovery's only root is synthetic. Preserve ledger rows and make
        # those offline paths explicitly unavailable under the fixture root.
        absent = home / 'offline-sources'
        with open_ledger(path) as writer:
            for table, column in (('files', 'file_key'), ('ledger_sources', 'source_key')):
                writer.execute(f"""update {table}
                    set path=?||'/'||hex({column})||'.jsonl', session_dir=?""",
                    (str(absent), str(absent)))
            writer.commit()
        self.source = write_source(home, task='dashboard-benchmark-owned', count=0,
                                   cwd='/synthetic/dashboard-benchmark', at=self.first_at)
        append_rows(self.source, self._response())

    def append(self):
        self.index += 1
        append_rows(self.source, self._response())

    def _response(self):
        offset = self.index * 20 if self.rollout_quota else 0
        rows = response(self.index, at=self.first_at - timedelta(seconds=offset),
                        response_id=f'dashboard-owned-{self.index}' if self.index else None)
        if self.rollout_quota:
            rows[-1]['payload']['rate_limits'] = {
                'limitId': 'benchmark-owned', 'planType': 'pro',
                'primary': {'usedPercent': 20, 'windowDurationMins': 10080, 'resetsAt': self.reset},
            }
        return rows

    def capture(self):
        from codex_usage.agent_capture import capture_once
        from codex_usage.allowance_models import QuotaObservation
        from codex_usage.allowance_credits import CreditBalance
        from codex_usage.allowance_probe import QuotaRead

        now = (self.first_at + timedelta(seconds=self.index * 10 + 5) if self.rollout_quota
               else self.now - timedelta(seconds=60 - self.index))
        used = 20 + self.index
        stamp = now.isoformat()
        observation = QuotaObservation(stamp, 'benchmark-owned', 'primary', 'pro', used, 10080, self.reset)
        evidence = QuotaRead(stamp, 'pro', (observation,), credits=CreditBalance('100.125', True, False))

        def reject_discovery():
            raise RuntimeError('The synthetic capture attempted to discover a Codex executable')

        with patch('codex_usage.allowance_probe.discover_codex_executables', reject_discovery):
            with patch('codex_usage.allowance_capture.probe_allowance', return_value=evidence):
                result = capture_once(self.home, request_kind='manual', auto_transitions=False, max_workers=1)
        if result.outcome != 'success' or result.stats.worker_infrastructure_errors:
            raise RuntimeError(f'Synthetic capture failed: {result.error}')
        return result
