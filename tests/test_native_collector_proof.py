"""A native proof cannot be substituted by an older worker receipt or partial work."""
import json

import pytest

from native_collector_fixture import native_collector_proof
from release_tooling_support import load_tool

validate = load_tool("release.native_collector_proof").validate_collector_proof


def _proof(target="darwin-arm64"):
    proof = native_collector_proof(target)
    return proof, {"target": target, "collector_sha256": proof["collector_sha256"]}


def _files(proof):
    return {"collector-native.json": json.dumps(proof).encode()}


@pytest.mark.parametrize("target", ("darwin-arm64", "win32-x64"))
def test_native_proof_binds_package_and_target(target):
    proof, package = _proof(target)
    assert validate(_files(proof), package) == proof
    with pytest.raises(ValueError):
        validate(_files(proof), dict(package, collector_sha256="1" * 64))
    with pytest.raises(ValueError):
        validate(_files(proof), dict(package, target="linux-x64"))
    with pytest.raises(ValueError):
        validate(_files(proof), dict(package, target="win32-x64" if target == "darwin-arm64" else "darwin-arm64"))


@pytest.mark.parametrize("field, value", [
    ("contract", "collector-parallel-http-v1"), ("engine", "python"),
    ("sys_platform", "win32"), ("machine", "x86_64"), ("synthetic_probe", 1),
    ("method_names", ["initialize"]), ("cold.capture_run_id", True),
    ("cold.completed_events", 11999), ("cold.files_full_parsed", 11),
    ("cold.parse_bytes", 1), ("cold.source_bytes_read", 0), ("cold.agent_pid", False),
    ("unchanged.agent_pid", 123), ("unchanged.source_bytes_read", 1),
    ("unchanged.files_reused", 0), ("unchanged.ledger_revision", 3),
    ("append.parse_bytes", 0), ("append.source_bytes_read", 21_500_000),
    ("append.files_appended", 11), ("append.append_fallbacks", 1),
    ("append.total_tokens", 8400000), ("append.oracle_equal", 1),
    ("restart.request_kind", "manual"), ("restart.agent_pid", 100),
    ("restart.pending_bytes", False), ("restart.source_bytes_read", 1),
    ("restart.checkpoint_bytes", 1), ("restart.coverage_complete", False),
    ("restart_append.file_errors", 1), ("restart_append.pending_files", 1),
    ("restart_append.agent_pid", 100), ("restart_append.ledger_revision", "15"),
    ("restart_append.completed_events", 12012), ("checks.second_writer_refused", 1),
    ("checks.direct_owner", False), ("checks.single_process_audit", False),
    ("checks.stale_action_rejected", False), ("checks.integrity", None),
    ("cleanup.collector_observed_alive", False), ("cleanup.collector_observed_exited", 1),
    ("migration.backup_verified", False), ("migration.schema_after", 6),
    ("migration.speed_facts", 19), ("migration.coverage_complete", False),
    ("cold.worker_pids", [101, 102]), ("unexpected", True),
])
def test_native_proof_rejects_inconsistent_fields(field, value):
    proof, package = _proof()
    group, _, name = field.rpartition(".")
    (proof[group] if group else proof)[name] = value
    with pytest.raises(ValueError):
        validate(_files(proof), package)


def test_requires_native_file_and_unambiguous_json():
    proof, package = _proof()
    duplicate = '{"engine":"python",' + json.dumps(proof)[1:]
    for files in ({}, {"collector-parallel.json": json.dumps(proof)},
                  {"collector-native.json": duplicate}, _files([]), _files(None)):
        with pytest.raises(ValueError):
            validate(files, package)
    for key in proof:
        with pytest.raises(ValueError):
            validate(_files({k: v for k, v in proof.items() if k != key}), package)
