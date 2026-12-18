"""Local reuse is content-bound and can never stand in for hosted case proof."""
from copy import deepcopy
import json
from pathlib import Path
from threading import Barrier, Lock

import pytest

from release_tooling_support import load_tool
from qualification_fixture import visual_evidence

pre = load_tool("release.process_preflight")
candidate = load_tool("release.process_candidate")


@pytest.fixture(autouse=True)
def clean_pytest_options(monkeypatch):
    monkeypatch.delenv("PYTEST_ADDOPTS", raising=False)


@pytest.mark.parametrize("name", ["unknown", "scripts/release/new.py", ".github/workflows/package-vsix.yml",
    "src/codex_usage/reporting.py", "uv.lock", "scripts/usage_breakdown_fixture.py", "tests/new.py"])
def test_unknown_and_shared_changes_select_every_suite(name):
    assert pre.selection([name])[0] == list(pre.VISUALS)


def test_mapping_reports_each_path_and_preserves_deleted_old_names():
    chosen, reasons = pre.selection(["src/codex_usage/report_speed_old.py", "src/codex_usage/report_speed_new.py", "docs/note.md"])
    assert chosen == ["screenshots-allowance", "speed"]
    assert reasons["docs/note.md"] == [] and len(reasons) == 3


@pytest.mark.parametrize("cpus,override,expected", [(1, None, 1), (12, None, 2), (8, "1", 1), (2, "2", 2)])
def test_visual_workers_have_a_conservative_bound(monkeypatch, cpus, override, expected):
    monkeypatch.setattr(pre.os, "cpu_count", lambda: cpus)
    monkeypatch.delenv("CODEX_USAGE_PREFLIGHT_WORKERS", raising=False)
    if override is not None:
        monkeypatch.setenv("CODEX_USAGE_PREFLIGHT_WORKERS", override)
    assert pre.visual_workers() == expected
    monkeypatch.setenv("CODEX_USAGE_PREFLIGHT_WORKERS", "3")
    with pytest.raises(ValueError, match="must be 1 or 2"):
        pre.visual_workers()


def test_overlapping_layouts_are_bounded_and_drain_before_timing(tmp_path):
    gate = Barrier(2, timeout=5)
    lock, active, calls = Lock(), set(), []
    layouts = {"breakdown", "screenshots-allowance", "overlay"}
    suites = [*pre.VISUALS, "unknown"]

    def fake(args):
        suite = args[2]
        assert args[-1] == tmp_path / suite
        with lock:
            calls.append(suite)
            active.add(suite)
            assert len(active) <= 2
            if suite not in layouts:
                assert not active.intersection(layouts) and len(active) == 1
                assert set(calls[:3]) == layouts
        if suite in ("breakdown", "screenshots-allowance"):
            gate.wait()
        with lock:
            active.remove(suite)

    evidence, seconds = pre._visual_pass(suites, tmp_path, fake, 2)
    assert list(evidence) == list(seconds) == suites
    assert sorted(calls) == sorted(suites) and not active
    assert calls[3:] == ["speed", "hover", "unknown"]
    calls.clear()
    pre._visual_pass(suites, tmp_path, lambda args: calls.append(args[2]), 1)
    assert calls == suites


def test_layout_failure_aborts_before_timing_and_receipt(checkout, monkeypatch):
    directory, _ = checkout
    monkeypatch.setattr(pre, "changes", lambda base, root: ("a" * 40, ["unknown"]))
    monkeypatch.setenv("CODEX_USAGE_PREFLIGHT_WORKERS", "2")
    calls = []

    def fake(args):
        if "pytest" not in args:
            calls.append(args[2])
            if args[2] == "screenshots-allowance":
                raise RuntimeError("layout failure")

    with pytest.raises(RuntimeError, match="layout failure"):
        pre.preflight("v2.12.5", directory, run_command=fake, environment_reader=lambda: {})
    assert not {"hover", "speed"}.intersection(calls)
    assert not (directory / "preflight.json").exists()


def test_release_inputs_include_native_code_and_every_bound_tool(monkeypatch):
    required = ["native/Cargo.toml", "native/src/main.rs", "native/build.rs", ".cargo/config.toml",
                "native/crates/agent/tests/new test.rs", "native/qualification/report/new.mjs",
                "native/qualification/windows/desktop/new.py", "native/qualification/windows/workload.py",
                "native/packaging/executable.cjs", "native/editor/webview.cjs"]
    research = ["native/qualification/journeys/offline.py", "native/web-adapter/local.cjs",
                "native/packaging/local-only.cjs", "native/editor/private.py"]
    monkeypatch.setattr(candidate, "git", lambda *a, **k: "\0".join(required + research))
    assert candidate.pending_inputs(candidate.ROOT) == required


def test_actual_tracked_input_bytes_and_deletions_affect_identity(tmp_path, monkeypatch):
    monkeypatch.setattr(candidate, "git", lambda *a, **k: "new.py\0old.py\0" if "-z" in a else "")
    (tmp_path / "new.py").write_text("new")
    (tmp_path / "old.py").write_text("old")
    before = candidate.inputs(tmp_path)
    (tmp_path / "new.py").write_text("changed")
    (tmp_path / "old.py").unlink()
    after = candidate.inputs(tmp_path)
    assert before["new.py"] != after["new.py"] and after["old.py"] is None


def expected():
    return {"schema": 1, "base": "a" * 40, "inputs": "b" * 64, "environment": {"browser": "1"},
        "suites": ["speed"], "reasons": {"report_speed.py": ["speed"]}}


def test_complete_pass_reused_only_with_matching_inputs_and_raw_inventory(tmp_path, monkeypatch):
    monkeypatch.setattr(pre, "ROOT", tmp_path)
    monkeypatch.setattr(pre, "identity", lambda *a, **k: expected())
    monkeypatch.setattr(pre, "_local_environment", lambda: {})
    directory = tmp_path / "output/run"
    directory.mkdir(parents=True)
    calls = []

    def run(args):
        calls.append("fast" if "pytest" in args else "visual")
        if "scripts/run_visual_suite.py" in args:
            output = Path(args[-1]) / "speed"
            output.mkdir(parents=True)
            (output / "verification.json").write_text(json.dumps(visual_evidence("speed")))

    def engines():
        calls.append("probe")
        return {"chromium": "1"}

    def check():
        calls.clear()
        return pre.preflight("v2.12.5", directory, run_command=run, environment_reader=engines)["reused"]

    assert check() is False
    assert calls == ["fast", "probe", "visual", "probe"]
    assert check() is True
    assert calls == ["probe"]
    data = json.loads((directory / "preflight.json").read_text())
    raw = Path(data["evidence"]["speed"]) / "speed/verification.json"
    evidence = json.loads(raw.read_text())
    evidence["completed"].pop()
    raw.write_text(json.dumps(evidence))
    assert check() is False
    assert calls == ["fast", "probe", "visual", "probe"]

    latest = json.loads((directory / "preflight.json").read_text())
    raw = Path(latest["evidence"]["speed"]) / "speed/verification.json"

    def corrupt_during_probe():
        raw.write_text(json.dumps(evidence))
        return engines()

    with pytest.raises(ValueError, match="Visual case mismatch"):
        pre.preflight("v2.12.5", directory, run_command=run, environment_reader=corrupt_during_probe)


@pytest.mark.parametrize("field", ["inputs", "environment", "base", "suites"])
def test_stale_local_identity_rejected(field):
    actual = deepcopy(expected())
    actual[field] = "changed"
    with pytest.raises(ValueError, match="differ"):
        pre.validate_pass({"status": "local-preflight-only", "identity": actual}, expected())


def test_fast_contract_failure_never_yields_a_pass(tmp_path, monkeypatch):
    monkeypatch.setattr(pre, "ROOT", tmp_path)
    monkeypatch.setattr(pre, "identity", lambda *a, **k: expected())
    monkeypatch.setattr(pre, "_local_environment", lambda: {})

    def fail(args):
        assert args == [pre.sys.executable, "-m", "pytest", "-q", *pre.FAST_TESTS]
        assert {
            "tests/test_release_history.py", "tests/test_github_actions_workflow.py",
            "tests/test_sqlite_runtime_posix.py", "tests/test_sqlite_release_contract.py",
            "tests/test_qualification_runtime.py::test_native_build_fingerprint_ignores_run_local_path_shims",
            "tests/test_continuation_prefix.py::test_returning_checkpoint_inode_requires_an_exact_repair",
            "tests/test_continuation_prefix.py::test_replay_stays_excluded_through_exact_opening_restoration",
            "tests/test_breakdown_layout_snapshot.py", "tests/test_speed_tooltip_harness.py",
        } <= set(args)
        raise AssertionError("readable clock disagrees with exact instant")

    with pytest.raises(AssertionError, match="readable clock"):
        pre.preflight("v2.12.5", tmp_path / "output/run", run_command=fail,
            environment_reader=lambda: pytest.fail("browser launched before fast checks"))
    assert not (tmp_path / "output/run/preflight.json").exists()


def test_fast_checks_cannot_be_filtered_by_inherited_options(tmp_path, monkeypatch):
    monkeypatch.setattr(pre, "ROOT", tmp_path)
    monkeypatch.setenv("PYTEST_ADDOPTS", "--collect-only")
    with pytest.raises(ValueError, match="PYTEST_ADDOPTS"):
        pre.preflight("v2.12.5", tmp_path / "output/run", run_command=lambda args: pytest.fail(),
            environment_reader=lambda: pytest.fail())


def test_local_environment_binds_linked_sqlite_build_and_pytest(monkeypatch):
    from codex_usage import sqlite_runtime

    monkeypatch.setattr(pre, "command", lambda *a, **k: "node")
    monkeypatch.setattr(pre, "_browser_engines", lambda: pytest.fail())
    monkeypatch.setattr(sqlite_runtime, "identity", lambda: {"version": "1", "source_id": "a"})
    original = pre._local_environment()
    assert original["pytest"] == pytest.__version__
    monkeypatch.setattr(sqlite_runtime, "identity", lambda: {"version": "1", "source_id": "b"})
    assert pre._local_environment()["sqlite"] != original["sqlite"]


@pytest.fixture
def checkout(tmp_path, monkeypatch):
    monkeypatch.setattr(pre, "ROOT", tmp_path)
    state = {"inputs": "before", "tools": "before", "browser": "before"}
    monkeypatch.setattr(pre, "changes", lambda base, root: ("a" * 40, ["docs/note.md"]))
    monkeypatch.setattr(pre, "inputs", lambda root: {"docs/note.md": state["inputs"]})
    monkeypatch.setattr(pre, "_local_environment", lambda: {"node": state["tools"]})
    return tmp_path / "output/run", state


@pytest.mark.parametrize("change", ["inputs", "tools", "browser", "fast_tests"])
def test_changed_prior_pass_requires_fresh_checks_even_for_docs(checkout, change):
    directory, state = checkout
    calls = []

    def run(args):
        assert "pytest" in args
        calls.append("fast")

    def engines():
        calls.append("probe")
        return {"chromium": state["browser"]}

    first = pre.preflight("v2.12.5", directory, run_command=run, environment_reader=engines)
    assert first["suites"] == [] and calls == ["fast", "probe", "probe"]
    previous = Path(first["receipt"])
    if change == "fast_tests":
        data = json.loads(previous.read_text())
        data["fast_tests"].remove("tests/test_sqlite_runtime_posix.py")
        previous.write_text(json.dumps(data))
    else:
        state[change] = "after"
    calls.clear()
    result = pre.preflight("v2.12.5", directory, reuse=previous, run_command=run, environment_reader=engines)
    assert not result["reused"]
    assert calls == (["probe", "fast", "probe"] if change == "browser" else ["fast", "probe", "probe"])


@pytest.mark.parametrize("change", ["inputs", "tools"])
def test_change_during_fast_checks_stops_before_visual_work(checkout, monkeypatch, change):
    directory, state = checkout
    monkeypatch.setattr(pre, "changes", lambda base, root: ("a" * 40, ["unknown"]))

    def run(args):
        assert "pytest" in args
        state[change] = "after"

    with pytest.raises(ValueError, match="Inputs changed"):
        pre.preflight("v2.12.5", directory, run_command=run, environment_reader=lambda: {})
    assert not (directory / "preflight.json").exists()


def test_browser_change_during_pass_never_writes_receipt(checkout):
    directory, _ = checkout
    probes = iter([{"chromium": "before"}, {"chromium": "after"}])
    with pytest.raises(ValueError, match="Inputs changed"):
        pre.preflight("v2.12.5", directory, run_command=lambda args: None, environment_reader=lambda: next(probes))
    assert not (directory / "preflight.json").exists()


def test_changed_inputs_during_reuse_probe_cannot_copy_old_pass(checkout):
    directory, state = checkout
    first = pre.preflight("v2.12.5", directory, run_command=lambda args: None, environment_reader=lambda: {})
    other = directory.parent / "other"
    other.mkdir()

    def probe():
        state["inputs"] = "after"
        return {}

    with pytest.raises(ValueError, match="Inputs changed"):
        pre.preflight("v2.12.5", other, reuse=first["receipt"], run_command=lambda args: pytest.fail(),
            environment_reader=probe)
    assert not (other / "preflight.json").exists()


def test_unstaged_new_code_cannot_hide_from_input_fingerprint(tmp_path, monkeypatch):
    monkeypatch.setattr(candidate, "git", lambda *a, **k: "scripts/new.py")
    with pytest.raises(ValueError, match="Stage new"):
        candidate.inputs(tmp_path)


@pytest.mark.parametrize("dirty,allowed", [("docs/release.md", True), ("scripts/qualification.py", False)])
def test_resume_allows_only_receipt_guide_edits(tmp_path, monkeypatch, dirty, allowed):
    def git(*args, **kwargs):
        if args[0] == "branch":
            return "main"
        if args[0] == "diff":
            return dirty
        if args[0] == "remote":
            return "https://github.com/Wenjun-Mao/codex_usage.git"
        if args[0] == "ls-files":
            return "apps/owner-untracked.txt\ndocs/research/original-report.md"
        return "a" * 40
    monkeypatch.setattr(candidate, "git", git)
    monkeypatch.setattr(candidate, "package_version", lambda root: "2.12.6")
    monkeypatch.setattr(candidate, "contract_identity", lambda root: "b" * 64)
    if allowed:
        assert candidate.candidate(root=tmp_path, allow_receipt_edits=True)["sha"] == "a" * 40
    else:
        with pytest.raises(ValueError, match="Commit tracked"):
            candidate.candidate(root=tmp_path, allow_receipt_edits=True)
