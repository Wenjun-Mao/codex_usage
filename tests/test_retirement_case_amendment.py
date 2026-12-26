"""A reviewed retirement cannot silently discard unrelated required coverage."""
import hashlib
import json
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
VERIFICATION = ROOT / "scripts/verification"


def _case_digest(cases):
    encoded = sorted(json.dumps(case, ensure_ascii=False, separators=(",", ":")) for case in cases)
    return hashlib.sha256("\n".join(encoded).encode()).hexdigest()


def _before_rust(baseline):
    data = json.loads((VERIFICATION / "rust-retirement.json").read_text())
    assert baseline["amendments"][-1] == {
        "manifest": "rust-retirement.json", "decision": data["decision"], "base_commit": data["base_commit"]}
    current = set(map(tuple, baseline["required"]))
    added = set(map(tuple, data["added"]))
    removed = {(module, name) for module, name, _ in data["removed"]}
    supplemental = {(module, name) for module, name, _ in data["supplemental"]}
    retained = {(module, name) for module, name, _ in data["retained"]}
    assert len(current) == len(baseline["required"])
    assert added <= current and not current.intersection(removed | supplemental)
    preserved = current - added
    assert len(retained) == 3 and retained <= preserved
    assert len(preserved) == data["preserved_count"] and _case_digest(preserved) == data["preserved_sha256"]
    prior = preserved | removed
    assert len(prior) == data["original_count"] == 2903
    assert _case_digest(prior) == data["original_sha256"] == (
        "db2ab0987326ea2033acd394a77542d11b60944c29bb2907591c2f4f50569137")
    return prior


def test_rust_replacement_map_is_exact_and_source_bound():
    raw = (VERIFICATION / "rust-retirement.json").read_bytes().replace(b"\r\n", b"\n")
    # This amendment is a reviewed, immutable link in the baseline chain.
    assert hashlib.sha256(raw).hexdigest() == "3a8732e24c97388113ba874c35d6c71d5e9361659d54ac289e4e8cefbc6fa627"
    data = json.loads(raw)
    assert data["schema"] == 1 and data["decision"] == "0078-private-rust-and-test-handoff"
    rows = data["removed"] + data["supplemental"]
    assert len(rows) == 410 and len({name for _, _, names in rows for name in names}) == 193
    rows += data["retained"]
    assert len({tuple(row[:2]) for row in rows}) == len(rows) == 413
    assert all(names and sorted(set(names)) == names for _, _, names in rows)
    owners = set()
    for source, names in data["suites"].items():
        path = ROOT / source
        assert path.resolve().is_relative_to(ROOT / "native") and path.suffix == ".rs"
        text = path.read_text(encoding="utf-8")
        for name in names:
            assert name not in owners and text.count(f"#[test]\nfn {name}(") == 1
            owners.add(name)
    assert len(owners) == 196 and owners == {name for _, _, names in rows for name in names}


def test_retirement_amendments_preserve_every_unrelated_required_case():
    manifest = json.loads((ROOT / "scripts/verification/task-transfer-retirement.json").read_text())
    assert manifest["decision"] == "0076-retire-task-transfer"
    for kind, name in (("python", "python-case-baseline.json"), ("extension", "extension-case-baseline.json")):
        baseline = json.loads((ROOT / "scripts/verification" / name).read_text())
        change = manifest[kind]
        cases = _before_rust(baseline) if kind == "python" else baseline["required"]
        current = {json.dumps(case, ensure_ascii=False, separators=(",", ":")) for case in cases}
        added = {json.dumps(case, ensure_ascii=False, separators=(",", ":")) for case in change["added"]}
        removed = {json.dumps(case, ensure_ascii=False, separators=(",", ":")) for case in change["removed"]}
        assert added <= current and not removed.intersection(current)
        inherited = current - added
        assert len(inherited) == change["preserved_count"]
        assert _case_digest(json.loads(case) for case in inherited) == change["preserved_sha256"]
        original = inherited | removed
        assert len(original) == change["original_count"]
        assert _case_digest(json.loads(case) for case in original) == change["original_sha256"]
        assert len(current) == len(cases)
    assert ["tests.test_agent_operations", "test_lane_can_promote_a_coalesced_capture_ahead_of_lower_priority_work"] not in manifest["python"]["removed"]
