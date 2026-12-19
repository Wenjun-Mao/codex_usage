"""Focused negative tests; the release smoke itself runs the packaged binary."""
import errno
import json
from pathlib import Path
import sys
from types import SimpleNamespace
from unittest.mock import Mock

import pytest

from codex_usage.speed_recovery import run_speed_recovery_slice
from release_tooling_support import load_tool

client = load_tool("smoke-test-packaged-agent")
native = load_tool("collector_smoke_native")
workload = load_tool("packaged_native_workload_smoke")
fixture = load_tool("observed_speed_fixture")


@pytest.fixture
def descriptor_wait(monkeypatch):
    owner = SimpleNamespace(pid=11, poll=Mock(return_value=None), returncode=None)
    path = Mock()
    valid = dict(pid=11, parent_pid=10, process_owner="transient", launch_id="trial",
                 codex_home="synthetic", api_version=1, port=1234, token="fixture")
    clock = SimpleNamespace(monotonic=Mock(return_value=0), sleep=Mock())
    monkeypatch.setattr(native, "os", SimpleNamespace(name="nt", getpid=lambda: 10))
    monkeypatch.setattr(native, "time", clock)
    return SimpleNamespace(read=path.read_bytes, owner=owner, valid=valid, clock=clock,
                           wait=lambda: native._descriptor(path, owner, "synthetic", "trial"))


@pytest.mark.parametrize("winerror", [None, 5, 32, 33])
def test_native_descriptor_handles_brief_windows_denial(descriptor_wait, winerror):
    d = descriptor_wait
    denied = PermissionError(errno.EACCES, "busy")
    if winerror is not None:
        denied.winerror = winerror
    d.read.side_effect = [FileNotFoundError(), denied, json.dumps(d.valid).encode()]
    assert d.wait() == d.valid
    assert d.owner.poll.call_count == d.read.call_count == 3


def test_native_descriptor_denial_does_not_extend_startup_or_mask_exit(descriptor_wait):
    d = descriptor_wait
    d.read.side_effect = PermissionError(errno.EACCES, "busy")
    d.clock.monotonic.side_effect = [0, 29.99, 30.01]
    with pytest.raises(TimeoutError, match="descriptor timeout"):
        d.wait()
    assert d.read.call_count == 1
    d.clock.monotonic.side_effect = None
    d.owner.poll.side_effect = [None, 1]
    with pytest.raises(ValueError, match="exited before ready"):
        d.wait()
    assert d.read.call_count == 2


def test_native_descriptor_denial_is_bounded_and_windows_only(descriptor_wait):
    d = descriptor_wait
    d.clock.monotonic.side_effect = range(100)
    d.read.side_effect = PermissionError(errno.EACCES, "denied")
    with pytest.raises(PermissionError, match="denied"):
        d.wait()
    assert d.read.call_count == 21
    native.os.name = "posix"
    with pytest.raises(PermissionError, match="denied"):
        d.wait()
    assert d.read.call_count == 22


def test_native_descriptor_unrelated_windows_errors_are_terminal(descriptor_wait):
    d = descriptor_wait
    denied = PermissionError(errno.EACCES, "unrelated")
    denied.winerror = 65
    for failure in (denied, PermissionError(errno.EPERM, "policy"), OSError(errno.EIO, "disk")):
        d.read.side_effect = failure
        with pytest.raises(OSError) as exc:
            d.wait()
        assert exc.value is failure
    d.clock.sleep.assert_not_called()


@pytest.mark.parametrize("invalid", [b"{", b'{"pid": 999}'])
def test_native_descriptor_invalid_data_after_denial_is_terminal(descriptor_wait, invalid):
    d = descriptor_wait
    d.read.side_effect = [PermissionError(errno.EACCES, "busy"), invalid, json.dumps(d.valid).encode()]
    with pytest.raises(ValueError):
        d.wait()
    assert d.read.call_count == 2


@pytest.mark.parametrize("args", [
    ["--native-evidence", "receipt"],
    ["--native", "--parallel-evidence", "receipt"],
    ["--native", "--native-evidence", "receipt", "--wal-evidence", "receipt"],
    ["--native", "--native-evidence", "agent"],
])
def test_invalid_evidence_flags_stop_before_launch(monkeypatch, args):
    monkeypatch.setattr(sys, "argv", ["smoke", "--executable", "agent", *args])
    with pytest.raises(SystemExit) as error:
        client.main()
    assert error.value.code == 2


def test_native_environment_requires_private_sandbox_and_local_probe(tmp_path, monkeypatch):
    root = tmp_path.resolve()
    for key in ("CODEX_USAGE_NATIVE_PROFILE", "CODEX_HOME", "CODEX_CLI_PATH", "CODEX_USAGE_NATIVE_SANDBOX"):
        monkeypatch.setenv(key, "not-the-test-profile")
    with pytest.raises(ValueError):
        native.native_environment(root, root.parent / "other")
    env = native.native_environment(root, root / "home")
    assert "CODEX_USAGE_NATIVE_PROFILE" not in env
    assert env["CODEX_USAGE_NATIVE_SANDBOX"] == str(root)
    assert env["CODEX_HOME"] == str(root / "home")
    assert Path(env["CODEX_CLI_PATH"]).parent == root
    marker = root / ".codex-usage-sandbox"
    assert marker.read_bytes() == b"codex-usage-test-v1\n"
    if sys.platform != "win32":
        assert marker.stat().st_mode & 0o777 == 0o600
    with pytest.raises(FileExistsError):
        native.native_environment(root, root / "home")


def test_missing_or_reordered_native_probe_cannot_hide_behind_a_complete_one(tmp_path):
    verify = load_tool("collector_smoke_environment").verify_synthetic_probe
    audit = tmp_path / "synthetic-rpc-methods.jsonl"
    sequence = ["initialize", "account/read", "account/rateLimits/read", "account/usage/read"]
    for extra in (sequence[:-1], list(reversed(sequence)), sequence * 2, []):
        audit.write_text("".join(json.dumps(method) + "\n" for method in sequence + extra))
        with pytest.raises(RuntimeError, match="synthetic collector probe"):
            verify(tmp_path, expected_runs=2)


@pytest.mark.parametrize("failure", [
    {"complete": False}, {"pending_files": 1}, {"pending_bytes": 1},
    {"stale_sources": 2}, {"history_gap_sources": 1}, {"captured_bytes": 0},
])
def test_successful_capture_with_incomplete_coverage_fails(monkeypatch, failure):
    desc = {"pid": 10, "codex_home": "synthetic"}
    coverage = dict(total_sources=2, captured_sources=2, stale_sources=0,
                    pending_files=0, pending_bytes=0, history_gap_sources=0,
                    total_bytes=1024, captured_bytes=1024, complete=True)
    status = dict(agent_pid=10, codex_home="synthetic", capture_running=False,
                  last_capture_outcome="success", last_capture_at="2026-10-01T00:00:00Z",
                  last_capture_error="", coverage={**coverage, **failure})
    monkeypatch.setattr(client, "_request", lambda *_: status)
    with pytest.raises(ValueError, match="Incomplete native capture"):
        native.ready(client, desc)


def test_native_audit_must_belong_to_direct_collector_and_current_capture(tmp_path):
    path = tmp_path / "audit.json"
    audit = dict(version=1, engine="native-rust", sys_platform="darwin", machine="arm64",
                 parent_pid=101, capture_run_id=3, usage_run=dict(
                     resolved_worker_count=1, worker_pids=[], span_count=0, max_concurrency=1,
                     used_serial_fallback=False, infrastructure_error="", file_error_count=0))
    path.write_text(json.dumps(audit))
    assert workload._audit(path, 3, 101)["engine"] == "native-rust"
    for run, pid in ((2, 101), (3, 102)):
        with pytest.raises(ValueError):
            workload._audit(path, run, pid)
    audit["usage_run"]["worker_pids"].append(102)
    path.write_text(json.dumps(audit))
    with pytest.raises(ValueError):
        workload._audit(path, 3, 101)


def test_migration_checks_real_snapshot_content_and_hash(tmp_path):
    home = tmp_path / "home"
    task = "019f0000-0000-7000-8000-000000000001"
    sessions = home / "sessions"
    sessions.mkdir(parents=True)
    (sessions / f"rollout-{task}.jsonl").write_text(client._fixture_jsonl(task, tmp_path / "project"))
    db, baseline = fixture.legacy_speed_home(home)
    run_speed_recovery_slice(db)
    reply = {"status": {"coverage": {"complete": True}}, "stats": {"file_errors": 0, "pending_files": 0}}
    result = native.verify_migration(db, baseline, reply, reply)
    assert result["speed_facts"] == 20 and result["backup_verified"] is True
    snapshot = next(db.parent.glob("*.schema-5-backup-*/snapshot.json"))
    receipt = json.loads(snapshot.read_bytes())
    receipt["sha256"] = "0" * 64
    snapshot.write_text(json.dumps(receipt))
    with pytest.raises(ValueError, match="digest"):
        native.verify_migration(db, baseline, reply, reply)
