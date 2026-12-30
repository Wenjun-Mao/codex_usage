"""A legacy qualification, a sandbox executable or an untested package cannot pass v3."""
import json
from pathlib import Path

import pytest

from native_release_fixture import native_cases, platform_evidence
from qualification_fixture import FixtureAPI, archives, package_bytes, policy, producer, zip_bytes
from release_tooling_support import load_tool


@pytest.mark.parametrize("name", ["THIRD_PARTY_NOTICES.txt", "extra.dll", "worker.exe", "service.py"])
def test_v3_must_ship_reviewed_notices_and_no_extra_runtimes(name):
    files = archives.zip_files(package_bytes(version="3.0.0"))
    files["extension/" + name] = b"wrong"
    with pytest.raises(ValueError, match="notices|runtime"):
        archives.package_identity(zip_bytes(files), "darwin-arm64", "3.0.0")


def test_v3_qualification_binds_both_collectors_and_an_actual_desktop_receipt():
    api = FixtureAPI(version="3.0.0")
    manifest = api.reader().freeze()
    assert set(manifest["packages"]) == {"darwin-arm64", "win32-x64"}
    api.add_gate("hosted", {"hosted.json": policy.canonical(manifest)})
    reader = api.reader()
    assert reader.hosted()[1] == manifest
    assert set(reader.runtime_preparation) == {"linux-core"}
    proof = reader.resolve("package-win32-x64", payload=True)["receipt"]["manifest"]
    assert proof["windows_desktop"]["package_sha256"] == manifest["packages"]["win32-x64"]["sha256"]
    assert proof["collector_native"]["collector_sha256"] == proof["native_runtime"]["collector_sha256"]
    assert proof["rust_tests"]["upgrade"]["passed"] == 1
    mac = reader.resolve("package-darwin-arm64", payload=True)["receipt"]["manifest"]["native_reports"]
    assert sum(row["reports"] for row in mac["scenarios"].values()) == 112
    assert "collector_parallel" not in proof


@pytest.fixture(scope="module")
def api():
    return FixtureAPI(version="3.0.0")


def test_interleaved_native_output_cannot_pass_as_a_complete_test():
    check = load_tool("release.native_tests")
    name, = check.REQUIRED["upgrade"]
    summary = "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;"
    raw = f'test {name} ... {{"codex_home":"private"}}\nok\n{summary}\n'
    with pytest.raises(ValueError, match=f"darwin-arm64/upgrade.*passed 0/1.*{name}") as exc:
        check.summarize(raw, "upgrade", "darwin-arm64")
    assert "private" not in str(exc.value)
    assert check.summarize(f"test {name} ... ok\n{summary}\n", "upgrade", "darwin-arm64")["passed"] == 1


@pytest.mark.parametrize("target", ["darwin-arm64", "win32-x64"])
def test_mapped_rust_cases_must_pass_once_by_name(target):
    check = load_tool("release.native_tests")
    raw = native_cases(target)["runs"]["workspace"]
    check.summarize(raw, "workspace", target)
    manifest = json.loads((policy.ROOT / "scripts/verification/rust-retirement.json").read_text())
    name = manifest["removed"][0][2][0]
    case = f"test {name} ... ok"
    # Keep every summary consistent and well over the previous minimum.
    for invalid in (raw.replace(case, "test unrelated ... ok"),
                    raw.replace("test fixture_0 ... ok", case),
                    raw.replace(case, f"test {name} ... ignored, optional\ntest unrelated ... ok")
                       .replace("0 ignored;", "1 ignored;")):
        with pytest.raises(ValueError, match=f"replacement cases.*{name}"):
            check.summarize(invalid, "workspace", target)


def test_qualify_workspace_includes_production_migration_features():
    runner = load_tool("qualify_rust")
    assert runner.WORKSPACE_FLAGS == [
        "--workspace", "--features", "usage-fleet/managed-export,usage-web/private-dashboard"]
    check = load_tool("release.native_tests")
    for target in policy.TARGETS:
        required = check.workspace_additions(target)
        assert "managed_export::tests::migration_requires_the_original_sealed_receipt" in required
        assert "retry_direct_conflict_and_large_bounded_results" in required
        assert ("installation_and_path_checks_fail_closed" in required) == (target == "darwin-arm64")
        pins = {name for name in required if name.startswith("rollout::receipt::volume::tests::")}
        assert len(pins) == (6 if target == "darwin-arm64" else 0)
        reuse = "a_changed_device_invalidates_snapshot_reuse_even_with_identical_ledger_facts"
        assert (reuse in required) == (target == "darwin-arm64")


@pytest.mark.parametrize("attribute", ["commands", "reports", "exports", "failed", "cases"])
def test_reference_checks_require_complete_package_bound_counts(api, attribute):
    check = load_tool("release.native_tests")
    raw = api.gate_files("package-darwin-arm64")[check.REPORTS]
    evidence = json.loads(raw)
    package = {"target": "darwin-arm64", "collector_sha256": evidence["collector_sha256"]}
    with pytest.raises(ValueError, match="foreign"):
        check.validate_native_reports({check.REPORTS: raw}, dict(package, collector_sha256="d"*64))
    evidence["scenarios"]["partial"][attribute] += 1
    with pytest.raises(ValueError, match="Incomplete"):
        check.validate_native_reports({check.REPORTS: policy.canonical(evidence)}, package)


@pytest.mark.parametrize("pair", [None, [True, 1], [1, 2], [0, 0], [1], [2, 2]])
def test_calendar_links_must_be_present_equal_and_counted(api, pair):
    check = load_tool("release.native_tests")
    evidence = json.loads(api.gate_files("package-darwin-arm64")[check.REPORTS])
    package = {"target": "darwin-arm64", "collector_sha256": evidence["collector_sha256"]}
    scenario = evidence["scenarios"]["history"]
    if pair is None:
        del scenario["calendar"]["today"]
    else:
        scenario["calendar"]["today"] = pair
    with pytest.raises(ValueError, match="calendar|Incomplete"):
        check.validate_native_reports({check.REPORTS: policy.canonical(evidence)}, package)
    if pair == [2, 2]:
        scenario["commands"] += 2
        assert check.validate_native_reports({check.REPORTS: policy.canonical(evidence)}, package) == evidence


@pytest.mark.parametrize("target", ["darwin-arm64", "win32-x64"])
def test_old_extension_inventory_is_insufficient_for_adoption(target, api):
    gate = f"package-{target}"
    original = api.gate_files(gate)
    old = FixtureAPI().gate_files(gate)
    for key in ("extension-tests.xml", "extension-inventory.json"):
        original[key] = old[key]
    with pytest.raises(ValueError, match="startup/handoff"):
        api.add_gate(gate, original)


@pytest.mark.parametrize("target", ["darwin-arm64", "win32-x64"])
def test_new_proofs_are_mandatory_and_cannot_be_mixed_with_legacy_inputs(target, api):
    gate = f"package-{target}"
    files = api.gate_files(gate)
    for name in platform_evidence(files["package.vsix"], target, api.source):
        removed = files.pop(name)
        with pytest.raises(ValueError):
            api.add_gate(gate, files)
        files[name] = removed
    for legacy in ("runtime-preparation.json", "collector-parallel.json"):
        with pytest.raises(ValueError, match="Python package"):
            api.add_gate(gate, {**files, legacy: b"{}"})


@pytest.mark.parametrize("name,path,replacement", [
    ("native-runtime", "collector_sha256", "f"*64),
    ("native-runtime", "cargo_lock_sha256", "d"*64),
    ("native-runtime", "rustc", "unknown"),
    ("native-runtime", "engine.managed_rollout", False),
    ("native-runtime", "engine.collector_version", "2.14.0"),
    ("native-runtime", "engine.source_id", "other"),
    ("native-runtime", "engine.compile_options", ["THREADSAFE=1"]),
    ("native-runtime", "imports", ["kernel32.dll", "VCRUNTIME140.dll"]),
    ("native-runtime", "triple", "x86_64-pc-windows-gnu"),
    ("sqlite-maintenance", "collector_sha256", "d"*64),
    ("sqlite-maintenance", "restarted.log_frames", 2),
    ("sqlite-maintenance", "completed.wal_after", 1),
    ("sqlite-maintenance", "records_equal", 1),
    ("rust-tests", "runs.upgrade", ""),
    ("rust-tests", "runs.workspace", "test result: ok. 1000 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;"),
    ("rust-tests", "target", "darwin-arm64"),
    ("windows-desktop", "package_sha256", "3"*64),
    ("windows-desktop", "host.commit", "4"*40),
    ("windows-desktop", "source_sha", "5"*40),
    ("windows-desktop", "passes", []),
    ("windows-desktop", "temporary_tree_removed", False),
])
def test_package_proofs_fail_closed(name, path, replacement, api):
    target = "win32-x64"
    gate = f"package-{target}"
    files = api.gate_files(gate)
    key = name + ".json"
    data = json.loads(files[key])
    parent = data
    *fields, last = path.split(".")
    for field in fields:
        parent = parent[field]
    parent[last] = replacement
    files[key] = policy.canonical(data)
    metadata = {"source": api.source,
        "package": archives.package_identity(files["package.vsix"], target, api.source["version"])}
    with pytest.raises(ValueError):
        producer.validate_payload(metadata, files, gate)


def test_release_build_selects_locked_agent_and_static_windows_crt(monkeypatch):
    builder = load_tool("build_native_agent")
    seen = []
    target = "win32-x64"
    triple = builder.TRIPLES[target]
    monkeypatch.setattr(builder.subprocess, "check_output",
                        lambda *_a, **_k: f"release: {builder.RUST_VERSION}\nhost: {triple}\n")
    monkeypatch.setattr(builder.subprocess, "run", lambda cmd, **kw: seen.append((cmd, kw)))
    exe = builder.build(target, {"RUSTFLAGS": "unrelated"})
    command, options = seen.pop()
    assert exe == Path(builder.BUILD) / triple / "release/codex-usage-agent.exe"
    assert command[:4] == ["cargo", "build", "--locked", "--release"]
    assert command[-4:] == ["--features", "marketplace", "--bin", "codex-usage-agent"]
    assert options["check"] and "RUSTFLAGS" not in options["env"]
    assert "target-feature=+crt-static" in options["env"]["CARGO_ENCODED_RUSTFLAGS"]
    with pytest.raises(ValueError, match="Require rustc"):
        builder.build("darwin-arm64", {})
    assert not seen


def test_native_compilation_assets_are_in_the_trusted_contract():
    files = set(policy.contract_files())
    assert {"native/Cargo.toml", "native/Cargo.lock", "native/crates/account/data/rates.json",
            "native/private-host/native-transport.cjs", "native/private-host/native-worker.cjs",
            "scripts/verification/rust-retirement.json",
            "native/crates/ledger/src/schema7.json", "native/crates/dashboard/styles/base.css",
            "native/qualification/windows/desktop/evidence.py", "native/crates/ledger/tests/released_rollout.py",
            "scripts/build_native_agent.py", "scripts/qualify_rust.py", "extensions/vscode/src/extension.ts"} <= files
    assert not any("/target/" in path for path in files)
