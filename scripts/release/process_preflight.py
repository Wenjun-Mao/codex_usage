"""Conservative local suite selection; these passes are never release proof."""
from concurrent.futures import ThreadPoolExecutor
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


FAST_TESTS = [
    [sys.executable, "scripts/qualify_checks.py", "metadata"],
    [sys.executable, "scripts/qualify_checks.py", "core"],
    ["cargo", "test", "--locked", "--manifest-path", "native/Cargo.toml",
     "-p", "usage-ingest", "-p", "usage-dashboard", "-p", "codex-usage-native",
     "--test", "comparison_ranking", "--test", "differential",
     "--test", "released_inputs", "--test", "monetary", "--test", "reconcile",
     "-p", "usage-query", "-p", "usage-signals", "--test", "clock", "--test", "overview",
     "--test", "allowance_replacement_saturation", "--test", "allowance_replacement_wording",
     "--test", "presentation", "--test", "returned", "--test", "history", "--test", "archive",
     "--test", "image_items", "--test", "media_replacement_projection"],
]
DOC_FILES = {"README.md", "CHANGELOG.md", "SUPPORT.md", "LICENSE", "LICENSE.txt",
    "extensions/vscode/README.md", "extensions/vscode/CHANGELOG.md", "extensions/vscode/SUPPORT.md"}


def selection(paths):
    reasons = {}
    for path in paths:
        if path.startswith("docs/") or path in DOC_FILES:
            reasons[path] = []
        elif path in {"native/qualification/visual/speed.mjs", "native/examples/qualification/speed.rs"}:
            reasons[path] = ["screenshots-allowance", "speed"]
        elif path in {"native/qualification/visual/economics.mjs", "native/examples/qualification/economics.rs"}:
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
        "machine": platform.machine(), "mac": platform.mac_ver()[0],
        "playwright": json.loads((ROOT / "native/qualification/node_modules/playwright-core/package.json").read_bytes())["version"],
        "rustc": command(["rustc", "-Vv"], capture=True), "sqlite": fingerprint(sqlite_identity()), "visual_workers": visual_workers(),
        "node": command(["node", "--version"], capture=True),
        "locale": {k: os.environ.get(k, "") for k in ("TZ", "LANG", "LC_ALL")}}


def _browser_engines():
    engines = json.loads(command(["node", "native/qualification/visual/engines.mjs"], capture=True, timeout=150))
    require(set(engines) == {"chromium", "webkit", "firefox"}, "Incomplete Playwright engines")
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
        for child in SCRIPTS[suite]:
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
    require(not os.environ.get("NODE_OPTIONS"), "Clear NODE_OPTIONS before local preflight")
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
    for args in FAST_TESTS:
        run_command(args)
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
