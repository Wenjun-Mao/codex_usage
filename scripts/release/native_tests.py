"""Validate named Rust executions, not counts or optional oracle cases."""
from collections import Counter
import json
import re

from .policy import ROOT, canonical, require

EVIDENCE = "rust-tests.json"
REPORTS = "native-reports.json"
STARTUP_CASES = {
    "Windows tilde homes use the profile for both separators, never the workspace",
    "tilde settings and environment homes resolve under the same profile",
    "activation, dashboard and polling share one launch throughout backup and verification",
    "a bounded startup timeout keeps the original launch for late authenticated ownership",
    "automatic startup cannot replay a stale home selection",
    "native refusal after a concurrent home switch never falls back to unguarded startup",
    "stale setup and service confirmations cannot change the new selection",
    "a selection change during discovery invalidates the previous healthy collector",
    "ownership replacement during service preflight preserves the registration",
    "a confirmed handoff can wait for one long upgrade without a concurrent launch",
    "a late replacement cannot complete handoff after an apparently successful capture",
    "native verification refusals preserve the recovery action without diagnostic paths",
    "activation stays responsive through adoption and service cancellation never grants removal",
    "a failed initial upgrade leaves the action visible without a background modal",
}
# Comparisons, rendered reports, non-calendar command links, CSV pairs.
CALENDAR_RANGES = {"all", "month", "recent", "today", "blankRange"}
REPORT_COUNTS = {
    "mixed": (91, 35, 4170, 20), "history": (113, 46, 7852, 20),
    "partial": (37, 16, 3442, 4), "weekly": (33, 14, 2126, 4), "empty": (4, 1, 34, 1),
    "ranking": (16, 7, 464, 1),
}


def validate_native_reports(files, package):
    require(package["target"] in {"darwin-arm64", "win32-x64"} and REPORTS in files,
            "Missing packaged report comparisons")
    data = json.loads(files[REPORTS])
    require(isinstance(data, dict) and isinstance(data.get("scenarios"), dict), "Missing report scenarios")
    scenarios = {}
    for name, (cases, reports, commands, exports) in REPORT_COUNTS.items():
        record = data["scenarios"].get(name)
        calendar = record.get("calendar") if isinstance(record, dict) else None
        keys = CALENDAR_RANGES if name in {"mixed", "history"} else set()
        require(isinstance(calendar, dict) and calendar.keys() == keys, "Incomplete calendar comparisons")
        for counts in calendar.values():
            require(isinstance(counts, list) and len(counts) == 2
                    and all(type(count) is int and 0 < count <= 100_000 for count in counts)
                    and counts[0] == counts[1], "Invalid calendar command pair")
            commands += sum(counts)
        scenarios[name] = {"cases": cases, "reports": reports, "commands": commands,
                           "exports": exports, "failed": 0, "calendar": calendar}
    expected = {"schema": 2, "contract": "ledger-facts+replay",
                "collector_sha256": package["collector_sha256"], "scenarios": scenarios}
    require(files[REPORTS] == canonical(expected), "Incomplete or foreign packaged report comparisons")
    return expected


GROUPS = {"workspace", "marketplace", "upgrade"}
SUMMARY = re.compile(r"test result: ok\. (\d+) passed; 0 failed; 0 ignored; "
                     r"0 measured; 0 filtered out; finished in [0-9.]+s")


def required_cases(target):
    """Audit list is reviewed separately from the runner; never bless its output."""
    inventory = json.loads((ROOT / "native/qualification/suite/rust-cases.json").read_bytes())
    require(target in ("darwin-arm64", "win32-x64")
            and inventory["schema"] == 1 and inventory.keys() == {"schema", "common", "darwin-arm64", "win32-x64"},
            "Incorrect native test baseline")
    for lane in ("common", "darwin-arm64", "win32-x64"):
        require(inventory[lane].keys() == GROUPS, "Invalid native test groups")
        for names in inventory[lane].values():
            require(names == sorted(set(names)) and all(re.fullmatch(r"[a-z0-9_:]+", n) for n in names),
                    "Malformed or duplicated native test baseline")
    required = {}
    for group in GROUPS:
        names = inventory["common"][group] + inventory[target][group]
        require(names and len(names) == len(set(names)), "Ambiguous native test baseline")
        required[group] = set(names)
    return required


def historical_witnesses():
    """A higher aggregate count must not hide a missing replacement case."""
    handoff = json.loads((ROOT / "scripts/verification/rust-retirement.json").read_bytes())
    # The earlier handoff's three then-retained cases also have native witnesses.
    cases = handoff["removed"] + handoff["supplemental"] + handoff["retained"]
    names = [name for suite in handoff["suites"].values() for name in suite]
    required = set(names)
    require(handoff["decision"] == "0078-private-rust-and-test-handoff"
            and len(handoff["retained"]) == 3 and len(cases) == 413
            and len(required) == len(names) == 196
            and all(re.fullmatch(r"[a-z][a-z0-9_]+", name) for name in names)
            and all(mapped for _, _, mapped in cases)
            and required == {name for _, _, mapped in cases for name in mapped},
            "Incomplete Rust replacement inventory")
    # These selectors now run inside usage-account against its actual private modules.
    moved = handoff["suites"]["native/crates/dashboard/tests/allowance_replacement_gap_windows.rs"]
    return {f"gaps::{name}" if name in moved else name for name in required}


def summarize(raw, group, target, expected):
    passed, suites, running = [], 0, None
    pending = set()
    for line in raw.splitlines():
        if not line or line == "Review worker subprocess tests passed":
            continue
        if start := re.fullmatch(r"running (\d+) tests?", line):
            require(running is None, "Unfinished native suite")
            running = int(start[1])
            initial = len(passed)
        elif slow := re.fullmatch(r"test ([a-z0-9_:]+) has been running for over 60 seconds", line):
            # Parallel libtest reports slow cases before their result. A notice
            # must resolve in this suite and can never replace a passing line.
            name = slow[1]
            require(running is not None and name in expected and name not in passed and name not in pending
                    and len(passed) - initial + len(pending) < running, "Invalid native progress notice")
            pending.add(name)
        elif case := re.fullmatch(r"test ([a-z0-9_:]+) \.\.\. ok", line):
            require(running is not None, "Test outside a native suite")
            pending.discard(case[1])
            passed.append(case[1])
        elif end := SUMMARY.fullmatch(line):
            require(running is not None and not pending and int(end[1]) == running == len(passed) - initial,
                    "Native per-suite counts differ")
            suites += 1
            running = None
        else:
            raise ValueError(f"Invalid or incomplete native output: {line[:100]}")
    require(suites and running is None, "Incomplete native test results")
    require(Counter(passed) == Counter(expected), f"Invalid native cases ({target}/{group}): "
            f"missing {sorted(expected - set(passed))[:5]}, unexpected {sorted(set(passed) - expected)[:5]}, "
            f"duplicates {sorted(n for n, count in Counter(passed).items() if count > 1)[:5]}")
    return {"passed": len(passed), "suites": suites}


def validate_native_tests(files, target):
    require(EVIDENCE in files, "Missing Rust test logs")
    data = json.loads(files[EVIDENCE])
    require(isinstance(data, dict) and data.get("target") == target
            and type(data.get("schema")) is int and data["schema"] == 2
            and isinstance(data.get("runs"), dict) and set(data["runs"]) == GROUPS
            and all(isinstance(raw, str) for raw in data["runs"].values())
            and files[EVIDENCE] == canonical(data), "Invalid Rust test evidence")
    required = required_cases(target)
    require(historical_witnesses() <= required["workspace"], "Missing earlier Rust handoff cases")
    return {group: summarize(raw, group, target, required[group]) for group, raw in data["runs"].items()}
