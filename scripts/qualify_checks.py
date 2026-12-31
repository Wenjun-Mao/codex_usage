"""Run the release-tool contracts and verify complete named execution receipts."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from xml.etree import ElementTree

from release.policy import ROOT, canonical, require
from verification.test_inventory import SUITE, validate_core, validate_node

QUALIFICATION = SUITE.parent
REPORTER = ROOT / "extensions/vscode/scripts/qualification-reporter.cjs"


def node_results(gate, directory):
    folders = [SUITE / gate]
    if gate == "core":
        folders += [QUALIFICATION / "report", QUALIFICATION / "windows/desktop"]
    sources = sorted(p for folder in folders for p in folder.glob("*.test.*")
                     if p.suffix in (".cjs", ".mjs"))
    if gate == "core":
        sources.extend(sorted((ROOT / "tests").glob("release_*.test.cjs")))
    require(sources, f"No declarations for {gate}")
    raw = directory / f"{gate}-tests.xml"
    events = directory / f"{gate}-inventory.json"
    for path in (raw, events):
        path.unlink(missing_ok=True)
    env = {**os.environ, "QUALIFICATION_PYTHON": sys.executable, "PYTHONDONTWRITEBYTECODE": "1"}
    try:
        subprocess.run(["node", "--test", "--test-concurrency=2", "--test-reporter=junit",
            f"--test-reporter-destination={raw}", f"--test-reporter={REPORTER.as_uri()}",
            f"--test-reporter-destination={events}", *sources], cwd=ROOT, env=env, check=True)
    except BaseException:
        events.unlink(missing_ok=True)
        if raw.exists() and raw.stat().st_size:
            try:
                for failure in ElementTree.parse(raw).iter("failure"):
                    print(failure.get("message"), failure.text or "", file=sys.stderr)
            except ElementTree.ParseError:
                print("Incomplete Node results", file=sys.stderr)
        raise
    return {file.name: file.read_bytes() for file in (raw, events)}


def linux_core(directory):
    require(sys.platform == "linux", "The Linux lane requires a Linux runner")
    output = directory / "linux-rust.json"
    output.unlink(missing_ok=True)
    crates = json.loads((SUITE / "linux-core.json").read_bytes())["crates"]
    args = [arg for name in crates for arg in ("-p", name)]
    result = subprocess.run(["cargo", "test", "--locked", "--manifest-path", "native/Cargo.toml",
        *args, "--no-fail-fast", "--", "--test-threads=3", "--color=never", "--format=pretty"],
        cwd=ROOT, stdout=subprocess.PIPE, text=True, encoding="utf-8")
    if result.returncode:
        print(result.stdout)
        result.check_returncode()
    data = canonical({"schema": 1, "platform": "linux", "crates": crates, "run": result.stdout})
    output.write_bytes(data)
    return {output.name: data}


def run(gate, directory, hosted):
    directory.mkdir(exist_ok=True, parents=True)
    files = node_results(gate, directory)
    if hosted and gate == "core":
        files.update(linux_core(directory))
    totals = validate_core(files, gate) if hosted else validate_node(files, gate)
    print(json.dumps({"gate": gate, "node": len(totals["passed"]), "rust": totals.get("rust")}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("gate", choices=["metadata", "core"])
    parser.add_argument("--output", type=Path, help="Retain gate evidence; core requires Linux.")
    options = parser.parse_args()
    if options.output:
        run(options.gate, options.output.resolve(), True)
    else:
        with TemporaryDirectory(prefix="cu-checks-") as tmp:
            run(options.gate, Path(tmp), False)
