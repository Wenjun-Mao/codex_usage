"""Conservative local suite selection; these passes are never release proof."""
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
from importlib.metadata import version
import json
import os
from pathlib import Path
import platform
import sys
from time import monotonic
from uuid import uuid4

from .policy import ROOT, VISUALS, fingerprint, require
from .process_candidate import changes, inputs
from .process_state import atomic_json, command
from run_visual_suite import SCRIPTS
from verification.visual_cases import validate_inventory


FAST_TESTS = (
    "tests/test_release_history.py",
    "tests/test_github_actions_workflow.py",
    "tests/test_sqlite_runtime_posix.py",
    "tests/test_sqlite_release_contract.py",
    "tests/test_qualification_runtime.py::test_native_build_fingerprint_ignores_run_local_path_shims",
    "tests/test_qualification_runtime.py::test_runtime_capability_probe_requires_native_modules",
    "tests/test_continuation_prefix.py::test_returning_checkpoint_inode_requires_an_exact_repair",
    "tests/test_continuation_prefix.py::test_replay_stays_excluded_through_exact_opening_restoration",
    "tests/test_continuation_rebind.py::test_absent_predecessor_replacement_retains_old_usage_and_counts_later_model_once",
    "tests/test_continuation_rebind.py::test_denied_checkout_cannot_hide_recovered_usage",
    "tests/test_breakdown_layout_snapshot.py",
    "tests/test_speed_tooltip_harness.py",
)
DOC_FILES = {"README.md", "CHANGELOG.md", "SUPPORT.md", "LICENSE", "LICENSE.txt",
    "extensions/vscode/README.md", "extensions/vscode/CHANGELOG.md", "extensions/vscode/SUPPORT.md"}


def selection(paths):
    reasons = {}
    for path in paths:
        if path.startswith("docs/") or path in DOC_FILES:
            reasons[path] = []
        elif path.startswith("src/codex_usage/report_speed") or path in {
            "scripts/check_speed_ui.py", "scripts/observed_speed_fixture.py",
            "scripts/verification/speed_tooltips.py"}:
            reasons[path] = ["screenshots-allowance", "speed"]
        elif path.startswith("src/codex_usage/report_economics") or path == "scripts/check_project_economics_ui.py":
            reasons[path] = ["screenshots-allowance"]
        else:
            # Unknown includes shared renderers, fixtures, tests, workflows and dependencies.
            reasons[path] = list(VISUALS)
    suites = [s for s in VISUALS if any(s in chosen for chosen in reasons.values())]
    return suites, reasons


def visual_workers():
    value = os.environ.get("CODEX_USAGE_PREFLIGHT_WORKERS")
    if value is None:
        return 2 if (os.cpu_count() or 1) >= 8 else 1
    require(value in {"1", "2"}, "CODEX_USAGE_PREFLIGHT_WORKERS must be 1 or 2")
    return int(value)


def _local_environment():
    from codex_usage.sqlite_runtime import identity as sqlite_identity

    return {"python": sys.version, "executable": sys.executable, "platform": platform.platform(),
        "machine": platform.machine(), "mac": platform.mac_ver()[0], "playwright": version("playwright"),
        "pytest": version("pytest"), "sqlite": fingerprint(sqlite_identity()), "visual_workers": visual_workers(),
        "node": command(["node", "--version"], capture=True),
        "locale": {k: os.environ.get(k, "") for k in ("TZ", "LANG", "LC_ALL")}}


def _browser_engines():
    from playwright.sync_api import sync_playwright
    with sync_playwright() as browser:
        engines = {}
        for name in ("chromium", "webkit", "firefox"):
            engine = getattr(browser, name)
            # A real public launch/close round trip also completes driver initialization.
            instance = engine.launch()
            try:
                engines[name] = {"sha256": sha256(Path(engine.executable_path).read_bytes()).hexdigest(),
                    "version": instance.version}
            finally:
                instance.close()
    return engines


def environment():
    return {**_local_environment(), "engines": _browser_engines()}


def identity(base, *, root=ROOT, env=None):
    base_sha, paths = changes(base, root)
    suites, reasons = selection(paths)
    return {"schema": 1, "base": base_sha, "inputs": fingerprint(inputs(root)),
        "environment": environment() if env is None else env, "suites": suites, "reasons": reasons}


def validate_pass(data, expected):
    require(isinstance(data, dict) and data.get("status") == "local-preflight-only" and data.get("identity") == expected,
        "Local preflight inputs/environment differ")
    require(data.get("fast_tests") == list(FAST_TESTS), "Missing fast harness checks")
    require(isinstance(data.get("evidence"), dict) and set(data["evidence"]) == set(expected["suites"]),
        "Missing local preflight suite")
    for suite, directory in data["evidence"].items():
        directory = Path(directory).resolve()
        require(directory.is_relative_to((ROOT / "output").resolve()), "Foreign local evidence path")
        for child, *_ in SCRIPTS[suite]:
            raw = directory / child / "verification.json"
            require(not raw.is_symlink() and raw.resolve().is_relative_to(directory), "Foreign local evidence file")
            inventory = json.loads(raw.read_text())
            require(isinstance(inventory, dict), "Malformed local visual inventory")
            validate_inventory(inventory, child)
    return data


def _with_engines(initial, engines):
    return {**initial, "environment": {**initial["environment"], "engines": engines}}


def _reuse_candidate(prior, initial):
    # Check cheap identity and complete evidence first. Saved engine details are
    # only a candidate; a live probe must match them before any pass is reused.
    try:
        data = json.loads(prior.read_text())
        engines = data["identity"]["environment"]["engines"]
        return validate_pass(data, _with_engines(initial, engines))
    except (ValueError, OSError, KeyError, TypeError):
        return None


def _visual_pass(suites, work, run_command, workers):
    def run(suite):
        output = work / suite
        start = monotonic()
        run_command([sys.executable, "scripts/run_visual_suite.py", suite, "--output", output])
        return str(output.resolve()), round(monotonic() - start, 3)

    # Each independent layout suite has its own client, temp home and evidence.
    # The two strict timing suites and any future suites always run alone.
    layouts = [s for s in ("breakdown", "screenshots-allowance", "overlay") if s in suites]
    results = {}
    if workers == 2 and len(layouts) > 1:
        with ThreadPoolExecutor(max_workers=2) as pool:
            results.update(zip(layouts, pool.map(run, layouts), strict=True))
    for suite in suites:
        if suite not in results:
            results[suite] = run(suite)
    evidence = {suite: results[suite][0] for suite in suites}
    seconds = {suite: results[suite][1] for suite in suites}
    return evidence, seconds


def preflight(base, directory, *, reuse=None, run_command=command, environment_reader=_browser_engines):
    directory = Path(directory)
    receipt = directory / "preflight.json"
    prior = Path(reuse) if reuse else receipt
    for path in (prior, receipt):
        require(not path.is_symlink() and path.resolve().is_relative_to((ROOT / "output").resolve()),
            "Local preflight receipt must stay under ignored output/")
    require(not os.environ.get("PYTEST_ADDOPTS"), "Clear PYTEST_ADDOPTS before local preflight")
    initial = identity(base, env=_local_environment())

    def check_inputs():
        require(identity(base, env=_local_environment()) == initial, "Inputs changed during local preflight")

    def checked_identity():
        engines = environment_reader()
        check_inputs()
        return _with_engines(initial, engines)

    data = _reuse_candidate(prior, initial) if prior.exists() else None
    expected = checked_identity() if data is not None else None
    if data is not None and data["identity"] == expected:
        # The raw suite files can change during the live browser probe.
        validate_pass(data, expected)
        atomic_json(receipt, data)
        return {"reused": True, "suites": expected["suites"], "receipt": str(receipt)}
    print(json.dumps({"preflight_selection": initial["reasons"]}, sort_keys=True), flush=True)
    run_command([sys.executable, "-m", "pytest", "-q", *FAST_TESTS])
    if expected is None:
        expected = checked_identity()
    else:
        check_inputs()
    work = directory / ("preflight-" + str(uuid4()))
    work.mkdir(parents=True)
    started = monotonic()
    evidence, seconds = _visual_pass(expected["suites"], work, run_command, visual_workers())
    visual_seconds = round(monotonic() - started, 3)
    require(checked_identity() == expected, "Inputs changed during local preflight")
    data = {"status": "local-preflight-only", "identity": expected, "fast_tests": list(FAST_TESTS),
        "evidence": evidence, "suite_seconds": seconds, "visual_wall_seconds": visual_seconds}
    validate_pass(data, expected)
    atomic_json(receipt, data)
    return {"reused": False, "suites": expected["suites"], "receipt": str(receipt)}
