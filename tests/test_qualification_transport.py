"""Source claims and partial REST lists are not qualification authority."""
import json
from types import SimpleNamespace
import subprocess

import pytest

import qualification_fixture
from qualification_fixture import FixtureAPI, GitHub, archives, policy, producer
from release_tooling_support import load_tool


@pytest.mark.parametrize("fault", [None, "checkout", "workflow-sha", "dirty"])
def test_producer_source_requires_actual_checkout_and_unchanged_tracked_inputs(monkeypatch, tmp_path, fault):
    env = {"GITHUB_REPOSITORY": policy.REPOSITORY, "GITHUB_REPOSITORY_ID": "123", "GITHUB_REF": "refs/heads/main",
        "GITHUB_EVENT_NAME": "workflow_dispatch", "GITHUB_SHA": "a" * 40,
        "QUALIFICATION_WORKFLOW_SHA": "a" * 40, "QUALIFICATION_PROBE": "false"}
    if fault == "workflow-sha":
        env["QUALIFICATION_WORKFLOW_SHA"] = "c" * 40
    calls = []

    def run(command, **kwargs):
        calls.append(command)
        if command[1] == "rev-parse":
            return SimpleNamespace(stdout=("c" if fault == "checkout" else "a") * 40)
        if command[1] == "diff" and fault == "dirty":
            raise subprocess.CalledProcessError(1, command)
        return SimpleNamespace(stdout="")

    monkeypatch.setattr(producer.subprocess, "run", run)
    monkeypatch.setattr(producer, "contract_files", lambda _: ["trusted.py"])
    monkeypatch.setattr(producer, "contract_identity", lambda _: "b" * 64)
    monkeypatch.setattr(producer, "package_version", lambda _: "2.12.2")
    if fault:
        with pytest.raises((ValueError, subprocess.CalledProcessError)):
            producer.source_context(tmp_path, env)
    else:
        assert producer.source_context(tmp_path, env)["sha"] == "a" * 40
        assert [command[1] for command in calls] == ["rev-parse", "ls-files", "diff"]


@pytest.mark.parametrize("fault", ["incomplete", "duplicate", "total-type"])
def test_rest_inventory_is_complete_unique_and_typed(fault):
    api = GitHub()
    response = {"total_count": 2, "rows": [{"id": 1}, {"id": 2}]}
    if fault == "incomplete":
        response["rows"].pop()
    elif fault == "duplicate":
        response["rows"][1]["id"] = 1
    else:
        response["total_count"] = True
    api.raw = lambda endpoint: json.dumps(response).encode()
    with pytest.raises(ValueError):
        api.pages("synthetic", "rows")


def test_production_promotion_is_blocked_before_network_or_credentials(tmp_path, monkeypatch):
    qualification = load_tool("qualification")
    monkeypatch.setattr(qualification, "PROMOTION_ENABLED", False)
    monkeypatch.setattr(qualification, "proof_reader", lambda *args, **kwargs: pytest.fail("Blocked promotion must not download proof"))
    with pytest.raises(ValueError, match="independently retained"):
        qualification.main(["validate-publication", "--run", "77", "--attempt", "1", "--ref", "refs/tags/v2.12.2",
            "--promotion-run", "99", "--promotion-attempt", "1", "--output", str(tmp_path)])


def test_disabled_package_check_refuses_before_reading_proof(tmp_path, monkeypatch):
    qualification = load_tool("qualification")
    monkeypatch.setattr(qualification, "PROMOTION_ENABLED", False)
    monkeypatch.setattr(type(tmp_path), "read_text", lambda *args, **kwargs: pytest.fail("Disabled check must not read proof"))
    with pytest.raises(ValueError, match="independently retained"):
        qualification.main(["check-files", "--directory", str(tmp_path)])


@pytest.mark.parametrize("fault", ["missing", "target", "digest", "producer", "receipt-hash"])
def test_runtime_preparation_evidence_is_required_and_bound_in_original_receipt(fault):
    api = FixtureAPI()
    fields = load_tool("release.runtime_proof")
    gate = "core"
    evidence = {"schema": 1, "target": "linux-core", "mode": "restored", "seconds": 3.456,
        "input_sha256": "a" * 64, "artifact_sha256": "c" * 64, "artifact_id": 234,
        "producer": {"run": 123, "attempt": 2, "source": "b" * 40, "workflow": fields.PRODUCER_WORKFLOW}}
    files = api.gate_files(gate)
    files[fields.RUNTIME_EVIDENCE] = policy.canonical(evidence)
    metadata = {"files": {key: archives.file_identity(raw) for key, raw in files.items()}}
    origin = {"run": 77}
    assert producer.validate_payload(metadata, files, gate, origin=origin)["runtime_preparation"] == evidence
    if fault == "missing":
        files.pop(fields.RUNTIME_EVIDENCE)
    elif fault == "target":
        evidence["target"] = "macos-package"
    elif fault == "digest":
        evidence["artifact_sha256"] = "different"
    elif fault == "producer":
        evidence["producer"]["run"] = origin["run"]
    else:
        api.rewrite_receipt(gate, lambda receipt: receipt["manifest"]["runtime_preparation"].update(seconds=12))
        with pytest.raises(ValueError, match="Runtime preparation evidence hash differs"):
            api.reader().resolve(gate)
        return
    if fault != "missing":
        files[fields.RUNTIME_EVIDENCE] = policy.canonical(evidence)
        metadata["files"][fields.RUNTIME_EVIDENCE] = archives.file_identity(files[fields.RUNTIME_EVIDENCE])
    with pytest.raises(ValueError):
        producer.validate_payload(metadata, files, gate, origin=origin)


def restored_pair():
    fields = load_tool("release.runtime_proof")
    return {target: {"schema": 1, "target": target, "mode": "restored", "seconds": i + .1,
        "input_sha256": str(i) * 64, "artifact_sha256": str(i + 2) * 64, "artifact_id": i,
        "producer": {"run": 321, "attempt": 3, "source": "b" * 40, "workflow": fields.PRODUCER_WORKFLOW}}
        for i, target in enumerate(fields.RUNTIME_TARGETS.values(), 1)}


@pytest.mark.parametrize("fault", ["run", "attempt", "source", "artifact_id", "artifact_sha256", "input_sha256"])
def test_freeze_rejects_individually_valid_but_inconsistent_pins(monkeypatch, fault):
    pair = restored_pair()
    mac = pair["macos-package"]
    if fault in mac["producer"]:
        mac["producer"][fault] = {"run": 99, "attempt": 2, "source": "a" * 40}[fault]
    else:
        mac[fault] = pair["linux-core"][fault]
    monkeypatch.setattr(qualification_fixture, "runtime_evidence",
        lambda target: {"runtime-preparation.json": policy.canonical(pair[target])})
    with pytest.raises(ValueError, match="successful producer|Distinct targets"):
        FixtureAPI().reader().freeze()


@pytest.mark.parametrize("fallback", [False, True])
def test_hosted_runtime_timing_is_read_from_both_receipts_without_changing_manifest(monkeypatch, fallback):
    pair = restored_pair()
    if fallback:
        pair["linux-core"] = {"schema": 1, "target": "linux-core", "mode": "built",
            "reason": "producer-or-download/ValueError", "seconds": 592, "input_sha256": "a" * 64}
    monkeypatch.setattr(qualification_fixture, "runtime_evidence",
        lambda target: {"runtime-preparation.json": policy.canonical(pair[target])})
    api = FixtureAPI()
    manifest = api.reader().freeze()
    assert "runtime_preparation" not in manifest
    api.add_gate("hosted", {"hosted.json": policy.canonical(manifest)})
    reader = api.reader()
    assert reader.hosted()[1] == manifest
    assert reader.runtime_preparation == pair
