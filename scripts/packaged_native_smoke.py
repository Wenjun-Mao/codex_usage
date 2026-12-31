"""Packaged native collector smoke, with one outer ownership boundary per driver."""
from hashlib import file_digest
import json
import os
from pathlib import Path
import sys
import tempfile
import time

from collector_smoke_environment import isolated_environment, verify_synthetic_probe
from collector_smoke_native import native_environment, running, verify_lock
from collector_smoke_owner import run_driver
from collector_smoke_environment import _client
from verification.fixture import build_fixture
from packaged_native_workload_smoke import Workload
from packaged_wal_smoke import run_acceptance as wal_acceptance
from release.native_collector_proof import validate_collector_proof
from release.policy import canonical, require


def _digest(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def exercise(executable, *, stop_after_cold=False):
    with tempfile.TemporaryDirectory(prefix="codex-usage-agent-smoke-") as raw:
        root = Path(raw).resolve()
        home = root / "home"
        settings = root / "settings.json"
        settings.write_text(json.dumps({"schema_version": 1, "codex_home": str(home),
            "capture_interval_minutes": None, "background_capture": False,
            "daily_update_checks": False, "onboarding_complete": True,
            "timezone": "UTC", "theme": "night", "auto_project_transitions": False}))
        launch = ([str(executable)], settings, home, root, native_environment(root, home))
        workload = Workload(root, home)
        audit = root / "capture.json"
        with running(*launch, audit=audit) as (client, desc):
            revision = workload.capture(client, desc, audit, "cold", 1, startup=True)
            if stop_after_cold:
                # The parent observes the actual agent alive, forces timeout,
                # and verifies that the whole owned group/Job exited.
                require(root.parent == Path.cwd() and root.parent.name.startswith("native-driver-"),
                        "Expected driver-owned temporary directory")
                with (root.parent / "state.json").open("xb") as stream:
                    stream.write(canonical({"pid": desc["pid"]}))
                while True:
                    time.sleep(1)
            verify_lock(*launch, client, desc, revision)
            revision = workload.capture(client, desc, audit, "unchanged", 2)
            action, _ = workload.report(client, desc, revision)
            workload.append()
            revision = workload.capture(client, desc, audit, "append", 3)
            _, export = workload.report(client, desc, revision, stale=action)
        workload.after_shutdown()

        audit = root / "restart.json"
        with running(*launch, audit=audit) as (client, desc):
            revision = workload.capture(client, desc, audit, "restart", 4, startup=True)
            action, restarted = workload.report(client, desc, revision)
            require(restarted == export, "Native restart changed the activity export")
            workload.append()
            revision = workload.capture(client, desc, audit, "restart_append", 5)
            workload.report(client, desc, revision, stale=action)
        workload.after_shutdown()
        probe = verify_synthetic_probe(root, expected_runs=5)
        return {"contract": "collector-native-http-v2", "accounting": "synthetic-rows+negative-controls", **workload.proof, **probe,
                "checks": {
                    "direct_owner": True, "single_process_audit": True, "second_writer_refused": True,
                    "clean_shutdown": True, "sources_unchanged": True, "warm_report": True,
                    "csv_exact": True, "storage_exact": True, "stale_action_rejected": True,
                    "history_opened": True, "restart_csv_equal": True, "integrity": "ok",
                }}


def _owned(executable, fixture, *, cleanup=False):
    # Put every nested TemporaryDirectory under the outer owner. A hard kill
    # never relies on a child finally block to remove its sandbox.
    with tempfile.TemporaryDirectory(prefix="native-driver-") as raw:
        root = Path(raw).resolve()
        environment = isolated_environment(root)
        environment.update(NATIVE_CORPUS=str(fixture), TEMP=str(root), TMP=str(root), TMPDIR=str(root),
                           NO_PROXY="127.0.0.1", PYTHONNOUSERSITE="1", PYTHONDONTWRITEBYTECODE="1")
        command = [sys.executable, str(Path(__file__).resolve()), str(executable)]
        if cleanup:
            return run_driver([*command, "--cleanup"], environment=environment, cwd=root,
                              stop_after_state=root / "state.json")
        result = run_driver(command, environment=environment, cwd=root, timeout_seconds=300)
        if result.returncode:
            raise RuntimeError(f"Native collector acceptance failed:\n{result.stderr}")
        return json.loads(result.stdout)


def run_acceptance(executable):
    require(__debug__, "Native acceptance requires enabled Python assertions")
    executable = Path(executable).resolve(strict=True)
    before = _digest(executable)
    fixture = build_fixture({"darwin": "darwin-arm64", "win32": "win32-x64"}[sys.platform])
    result = _owned(executable, fixture)
    proof = result["proof"]
    proof["cleanup"] = _owned(executable, fixture, cleanup=True)
    proof["collector_sha256"] = _digest(executable)
    package = {"collector_sha256": before,
               "target": {"darwin": "darwin-arm64", "win32": "win32-x64"}.get(sys.platform)}
    validate_collector_proof({"collector-native.json": canonical(proof)}, package)
    wal = result["wal"]
    wal["collector_sha256"] = proof["collector_sha256"]
    return proof, wal


if __name__ == "__main__":
    require(__debug__ and (os.name != "posix" or os.getpgrp() == os.getpid()),
            "Run via smoke-test-packaged-agent.py --native")
    binary = Path(sys.argv[1]).resolve(strict=True)
    proof = exercise(binary, stop_after_cold=sys.argv[2:] == ["--cleanup"])
    wal = wal_acceptance(binary)
    proof["migration"] = _client()._profile_smoke(binary)
    print(json.dumps({"proof": proof, "wal": wal}))
