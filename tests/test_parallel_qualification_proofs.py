"""Independent gate reads may overlap; authority and result order must not drift."""
from collections import Counter
from concurrent.futures import Future, ThreadPoolExecutor
from copy import deepcopy
from hashlib import sha256
import json
from threading import Barrier, Event, Lock, get_ident

import pytest

from publication_fixture import PublicationFixture
from qualification_fixture import FixtureAPI, GitHub, policy
from release_tooling_support import load_tool

proofs = load_tool("release.proofs")
qualification = load_tool("qualification")
PACKAGE = "package-darwin-arm64"


def archive(api, kind, gate):
    row = next(row for row in api.uploads if row["name"].startswith(f"{kind}-{gate}-"))
    return f"{api.prefix}/actions/artifacts/{row['id']}/zip"


def job_log(api, gate):
    return f"{api.prefix}/actions/jobs/{api.job_rows[gate]['id']}/logs"


def count_reads(api):
    counts, lock, raw = Counter(), Lock(), api.raw

    def read(endpoint):
        with lock:
            counts[endpoint] += 1
        return raw(endpoint)

    api.raw = read
    return counts


@pytest.mark.parametrize("stage", ["freeze", "hosted"])
def test_parallel_matches_serial_with_bounded_reads_and_exclusive_journal(monkeypatch, stage):
    api = FixtureAPI()
    with monkeypatch.context() as serial:
        serial.setattr(proofs, "GATE_READ_WORKERS", 1)
        expected = api.reader().freeze()
        if stage == "hosted":
            api.add_gate("hosted", {"hosted.json": policy.canonical(expected)})
            expected = api.reader().hosted()[1]
    api._cache.clear()
    limit = proofs.GATE_READ_WORKERS
    assert limit in (3, 4)
    first = {archive(api, "receipt", gate) for gate in list(expected["gates"])[:limit]}
    barrier = Barrier(limit, timeout=5)
    active = peak = bindings = 0
    owner, lock, raw = get_ident(), Lock(), api.raw
    binding = api.journal.current_binding

    def read(endpoint):
        nonlocal active, peak
        with lock:
            active += 1
            peak = max(peak, active)
        try:
            if endpoint in first:
                barrier.wait()
            return raw(endpoint)
        finally:
            with lock:
                active -= 1

    def current(*args, **kwargs):
        nonlocal bindings
        assert get_ident() == owner
        with lock:
            assert active == 0
        bindings += 1
        return binding(*args, **kwargs)

    api.raw = read
    api.journal.current_binding = current
    reader = api.reader()
    actual = reader.freeze() if stage == "freeze" else reader.hosted()[1]
    assert peak == limit and bindings == (3 if stage == "freeze" else 4)
    assert list(actual["gates"]) == list(expected["gates"])
    assert policy.canonical(actual) == policy.canonical(expected)


@pytest.mark.parametrize("stage", ["freeze", "hosted"])
def test_first_failure_follows_gate_order_not_completion_order(stage):
    api = FixtureAPI()
    gates = list(policy.GATES)
    if stage == "hosted":
        manifest = api.reader().freeze()
        gates = sorted(manifest["gates"])
        api.add_gate("hosted", {"hosted.json": policy.canonical(manifest)})
    first, second = (api.job_rows[gate]["id"] for gate in gates[:2])
    failed, logs = Event(), api.logs

    def reversed_errors(job_id):
        if job_id == first:
            assert failed.wait(timeout=5)
            return "missing original marker"
        if job_id == second:
            failed.set()
            raise RuntimeError("later gate failed first")
        return logs(job_id)

    api.logs = reversed_errors
    reader = api.reader()
    with pytest.raises(ValueError, match="unique original-job log marker"):
        getattr(reader, stage)()
    assert not reader._packages


def test_copied_attempts_share_one_jobs_page_but_each_checks_its_own_original_log():
    api = FixtureAPI()
    copied = deepcopy(api.jobs_by_attempt[1])
    for job in copied:
        job.update(id=job["id"] + 100, run_attempt=2)
    api.jobs_by_attempt[2] = copied
    api.run_data["run_attempt"] = 2
    counts = count_reads(api)
    manifest = api.reader().freeze()
    for attempt in (1, 2):
        assert counts[f"{api.prefix}/actions/runs/77/attempts/{attempt}/jobs?per_page=100&page=1"] == 1
    for gate, reference in manifest["gates"].items():
        assert reference["originating_attempt"] == 1
        assert reference["producer_job_id"] == api.job_rows[gate]["id"]
        assert counts[job_log(api, gate)] == 1
        assert counts[archive(api, "payload", gate)] == 1
    copied[2]["started_at"] = "2026-10-13T01:00:00Z"
    api._cache.clear()
    with pytest.raises(ValueError, match="Stale producer evidence"):
        api.reader().freeze()


def test_coordinator_timing_is_optional_and_never_changes_dry_run_proof(tmp_path, monkeypatch, capsys):
    import json
    api = PublicationFixture(version="2.14.0")
    monkeypatch.setattr(qualification, "proof_reader", lambda *args, **kwargs: api.reader())
    (tmp_path / "unwritable/runtime-timing.json").mkdir(parents=True)
    for directory, flags in (("standard", []), ("local", ["--runtime-timing"]), ("unwritable", ["--runtime-timing"])):
        qualification.main(["inspect", "--run", "77", "--attempt", "1",
            "--output", str(tmp_path / directory), *flags])
    assert not (tmp_path / "standard/runtime-timing.json").exists()
    original = (tmp_path / "standard/qualified.json").read_bytes()
    assert original == (tmp_path / "local/qualified.json").read_bytes()
    assert original == (tmp_path / "unwritable/qualified.json").read_bytes()
    assert "Optional runtime timing unavailable" in capsys.readouterr().err
    timing = json.loads((tmp_path / "local/runtime-timing.json").read_bytes())
    assert timing["manifest_sha256"] == json.loads(original)["manifest_sha256"]
    assert set(timing["runtime_preparation"]) == {"linux-core", "macos-package"}


def test_each_independent_inspection_reads_one_receipt_log_and_exact_package_per_target(tmp_path):
    api = PublicationFixture(version="2.14.0")
    counts = count_reads(api)
    for invocation in (1, 2):
        directory = tmp_path / str(invocation)
        reader = api.reader()
        result = qualification.inspect_qualified(reader, directory)
        assert result["manifest_sha256"] == policy.fingerprint(result["manifest"])
        assert len(reader._packages) == len(policy.TARGETS)
        assert all("files" not in proof for proof in reader._packages.values())
        for target in policy.TARGETS:
            gate = f"package-{target}"
            assert counts[archive(api, "receipt", gate)] == invocation
            assert counts[job_log(api, gate)] == invocation
            assert counts[archive(api, "payload", gate)] == invocation
            package = (directory / f"codex-usage-companion-{target}.vsix").read_bytes()
            assert sha256(package).hexdigest() == result["manifest"]["packages"][target]["sha256"]
        assert counts[archive(api, "payload", "visual-hover")] == invocation
        assert counts[archive(api, "payload", "core")] == 0
    assert (tmp_path / "1/qualified.json").read_bytes() == (tmp_path / "2/qualified.json").read_bytes()


def test_package_upgrade_is_private_and_reopens_transport_even_after_success():
    api = FixtureAPI()
    reader, counts = api.reader(), count_reads(api)
    proof = reader.resolve(PACKAGE)
    assert proof["files"] is None
    receipt = deepcopy(proof["receipt"])
    proof["receipt"]["payload"]["id"] += 1
    proof["receipt"]["manifest"]["package"]["sha256"] = "0" * 64
    full = reader.receipt(PACKAGE, str(proof["receipt_id"]), proof["receipt_digest"], payload=True)
    assert full["receipt"] == receipt and "package.vsix" in full["files"]
    full["receipt"]["manifest"].clear()
    assert reader.resolve(PACKAGE)["receipt"] == receipt
    wire = archive(api, "payload", PACKAGE)
    api.bodies[wire] += b"tampered"
    with pytest.raises(ValueError, match="Downloaded artifact digest/size mismatch"):
        reader.resolve(PACKAGE, payload=True)
    assert counts[wire] == 2
    assert counts[archive(api, "receipt", PACKAGE)] == counts[job_log(api, PACKAGE)] == 1


def test_package_upgrade_reconstructs_and_compares_the_full_manifest():
    api = FixtureAPI()
    api.rewrite_receipt(PACKAGE, lambda row: row["manifest"]["extension_tests"]["passed"].pop())
    reader = api.reader()
    reader.resolve(PACKAGE)
    with pytest.raises(ValueError, match="Producer payload/declaration mismatch"):
        reader.resolve(PACKAGE, payload=True)


def test_package_cache_rejects_invalid_inputs_and_never_aliases_another_key():
    api = FixtureAPI()
    reader = api.reader()
    proof = reader.resolve(PACKAGE)
    identifier, digest = proof["receipt_id"], proof["receipt_digest"]
    for bad in (None, [], True, "A" * 64, digest[:-1], digest + "\n"):
        with pytest.raises(ValueError, match="Invalid SHA-256"):
            reader.receipt(PACKAGE, identifier, bad, payload=True)
    for bad in (True, float(identifier), "0" + str(identifier)):
        with pytest.raises(ValueError, match="Invalid"):
            reader.receipt(PACKAGE, bad, digest, payload=True)
    with pytest.raises(ValueError, match="Invalid payload"):
        reader.receipt(PACKAGE, identifier, digest, payload=1)
    with pytest.raises(ValueError, match="REST artifact digest mismatch"):
        reader.receipt(PACKAGE, identifier, "0" * 64, payload=True)
    with pytest.raises(ValueError, match="REST artifact digest mismatch"):
        reader.receipt(PACKAGE, identifier - 1, digest, payload=True)
    with pytest.raises(ValueError, match="Foreign receipt contract/gate"):
        reader.receipt("package-win32-x64", identifier, digest, payload=True)
    api.bodies[job_log(api, PACKAGE)] = b"missing"
    with pytest.raises(ValueError, match="unique original-job log marker"):
        api.reader().receipt(PACKAGE, identifier, digest, payload=True)


@pytest.mark.parametrize("field,value", [("originating_attempt", True), ("producer_job_id", float),
    ("receipt_sha256", "0" * 64), ("receipt_digest", []), ("receipt_id", float)])
def test_tampered_frozen_references_fail_even_after_priming_a_package(field, value):
    api = FixtureAPI()
    manifest = api.reader().freeze()
    reference = manifest["gates"][PACKAGE]
    reference[field] = float(reference[field]) if value is float else value
    api.add_gate("hosted", {"hosted.json": policy.canonical(manifest)})
    reader = api.reader()
    reader.resolve(PACKAGE)
    with pytest.raises(ValueError, match="Frozen producer identity|Invalid"):
        reader.hosted()
    assert not reader._packages


@pytest.mark.parametrize("stage,kind", [("freeze", "receipt"), ("freeze", "payload"), ("hosted", "receipt")])
def test_corrupted_worker_download_fails_without_publishing_partial_cache(stage, kind):
    api = FixtureAPI()
    if stage == "hosted":
        api.add_gate("hosted", {"hosted.json": policy.canonical(api.reader().freeze())})
    api.bodies[archive(api, kind, "visual-speed")] += b"tampered"
    reader = api.reader()
    with pytest.raises(ValueError, match="Downloaded artifact digest/size mismatch"):
        getattr(reader, stage)()
    assert not reader._packages


def test_concurrent_json_failure_reaches_both_readers_without_poisoning_the_cache(monkeypatch):
    api = GitHub()
    waiting = Event()
    responses = iter([b"{", b'{"id": 1}'])

    class ObservedFuture(Future):
        def result(self, timeout=None):
            waiting.set()
            return super().result(timeout=5)

    def read(endpoint):
        assert waiting.wait(timeout=5)
        return next(responses)

    monkeypatch.setattr(load_tool("release.github"), "Future", ObservedFuture)
    api.raw = read
    with ThreadPoolExecutor(max_workers=2) as pool:
        requests = [pool.submit(api.json, "synthetic") for _ in range(2)]
        for request in requests:
            with pytest.raises(json.JSONDecodeError):
                request.result(timeout=10)
    assert not api._pending
    assert api.json("synthetic") == api.json("synthetic") == {"id": 1}
    assert not api._pending
