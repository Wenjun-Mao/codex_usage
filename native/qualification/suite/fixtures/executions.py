"""Synthetic execution receipts, never used as qualification input."""
import json
from xml.etree import ElementTree

from release import policy
from verification.test_inventory import SUITE
from native_release_fixture import results


def node_evidence(scope):
    baseline = json.loads((SUITE / f"{scope}.json").read_bytes())
    identities = [[path, name] for path, names in baseline.items() for name in names]
    xml = ElementTree.Element("testsuite", tests=str(len(identities)))
    for path, name in identities:
        ElementTree.SubElement(xml, "testcase", name=name, file=path)
    inventory = {"schema": 1, "complete": True, "collected": identities,
        "cases": [{"identity": case, "outcome": "passed", "skipped": False, "todo": False} for case in identities],
        "summaries": [{"success": True, "counts": {"tests": len(identities), "passed": len(identities),
            "topLevel": len(identities), "failed": 0, "cancelled": 0, "skipped": 0, "todo": 0, "suites": 0}}]}
    files = {f"{scope}-tests.xml": ElementTree.tostring(xml),
             f"{scope}-inventory.json": policy.canonical(inventory)}
    if scope == "core":
        linux = json.loads((SUITE / "linux-core.json").read_bytes())
        files["linux-rust.json"] = policy.canonical({"schema": 1, "platform": "linux",
            "crates": linux["crates"], "run": results(linux["required"])})
    return files
