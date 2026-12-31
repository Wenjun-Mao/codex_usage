"""Cross-check collected Node identities, final runner events and individual JUnit outcomes."""
import json
from pathlib import Path
from xml.etree import ElementTree

from release.policy import ROOT, canonical, require
from release.native_tests import summarize

SUITE = ROOT / "native/qualification/suite"


def _xml_cases(raw):
    root = ElementTree.fromstring(raw)
    for suite in root.iter("testsuite"):
        cases = list(suite.iter("testcase"))
        expected = {"tests": len(cases), "failures": sum(case.find("failure") is not None for case in cases),
            "errors": sum(case.find("error") is not None for case in cases),
            "skipped": sum(case.find("skipped") is not None for case in cases)}
        if any(suite.get(key) is not None and suite.get(key) != str(value) for key, value in expected.items()):
            raise ValueError("Raw JUnit totals differ from individual results")
    return list(root.iter("testcase"))


def validate_node(files, scope):
    require(scope in {"extension", "metadata", "core"}, "Foreign Node test scope")
    raw = files.get(f"{scope}-tests.xml")
    events = files.get(f"{scope}-inventory.json")
    require(raw and events, "Missing named execution proof")
    tests = _xml_cases(raw)
    inventory = json.loads(events)
    baseline = json.loads((SUITE / f"{scope}.json").read_bytes())
    expected = [(file, name) for file, names in baseline.items() for name in names]
    names = sorted(name for _, name in expected)
    require(expected and len(names) == len(set(names)), "Ambiguous required names")
    require(len(tests) == len(expected) and sorted(case.get("name", "") for case in tests) == names
            and not any(case.find(tag) is not None for case in tests for tag in ("failure", "error", "skipped")),
            "Missing, duplicated, skipped or failed JUnit cases")
    grouped = {name: file for file, name in expected}
    for case in tests:
        path = case.get("file", "").replace("\\", "/")
        source = grouped[case.get("name")]
        require(path == source or path.endswith("/" + source), "Foreign JUnit test source")
    counts = {"tests": len(tests), "passed": len(tests), "topLevel": len(tests), "failed": 0, "cancelled": 0, "skipped": 0, "todo": 0, "suites": 0}
    require(type(inventory.get("schema")) is int and inventory["schema"] == 1
            and inventory.get("complete") is True
            and canonical(inventory.get("summaries")) == canonical([{"success": True, "counts": counts}]),
            "Incomplete or inconsistent test completion")
    cases = inventory["cases"]
    identities = [tuple(case["identity"]) for case in cases]
    collected = [tuple(case) for case in inventory["collected"]]
    require(sorted(identities) == sorted(collected) == sorted(expected)
            and all(c.get("outcome") == "passed" and c.get("skipped") is False and c.get("todo") is False for c in cases),
            "Missing, skipped, substituted or uncollected Node tests")
    return {"passed": names, "identities": [list(case) for case in sorted(identities)]}


def validate_extension(files):
    result = validate_node(files, "extension")
    old = Path(__file__).with_name("extension-case-baseline.json")
    require(set(json.loads(old.read_bytes())["required"]) <= set(result["passed"]), "Lost prior extension cases")
    return result


def validate_core(files, gate):
    require("tests.xml" not in files and "inventory.json" not in files, "Superseded test receipt")
    result = validate_node(files, gate)
    if gate == "core":
        baseline = json.loads((SUITE / "linux-core.json").read_bytes())
        proof = json.loads(files["linux-rust.json"])
        names = baseline["required"]
        require(names == sorted(set(names)) and names and baseline["schema"] == 1
                and type(proof["schema"]) is int and proof["schema"] == 1
                and proof["crates"] == baseline["crates"] and proof["platform"] == "linux"
                and files["linux-rust.json"] == canonical(proof), "Invalid Linux core evidence")
        result["rust"] = summarize(proof["run"], "core", "linux", set(names))
    return result
