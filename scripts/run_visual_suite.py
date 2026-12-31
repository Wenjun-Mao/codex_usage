"""Build the Rust fixtures and run one independently retryable visual gate."""
import argparse
import json
import os
from pathlib import Path
import subprocess

from release.latency_context import runtime_context, validate_context
from verification.fixture import build_fixture
from verification.hover_measurements import validate_measurements
from verification.hover_process import run_hover
from verification.visual_cases import validate_inventory

SCRIPTS = {
    "screenshots-allowance": ("screenshots", "allowance", "economics", "identity"),
    "speed": ("speed",),
    "breakdown": ("breakdown",),
    "overlay": ("overlay",),
    "hover": ("hover",),
}


def run(suite, directory, binary, environment):
    proof = directory / "verification.json"
    proof.unlink(missing_ok=True)
    command = ["node", "native/qualification/visual/run.mjs", suite, str(binary), str(directory)]
    if suite in ("hover", "speed"):
        timing = runtime_context()
        origin = {**timing["origin"], "job_key": "visual"} if timing["execution"] == "hosted" else None
        policy = validate_context(timing, source=timing["source"], origin=origin)
        command.append(policy)
    if suite == "hover":
        process_file = directory / "process.json"
        process_file.unlink(missing_ok=True)
        process = run_hover(command, environment=environment, cwd=Path.cwd())
        evidence = json.loads(proof.read_bytes())
        validate_inventory(evidence, suite)
        evidence["timing_context"] = timing
        evidence["observation_summary"] = validate_measurements(evidence, policy=policy)
        proof.write_text(json.dumps(evidence, separators=(",", ":")) + "\n", encoding="utf-8")
        process_file.write_text(json.dumps(process, separators=(",", ":")) + "\n", encoding="utf-8")
    else:
        subprocess.run(command, env=environment, check=True)
        validate_inventory(json.loads(proof.read_bytes()), suite)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suite", choices=SCRIPTS)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--fail-case", default="", help="Explicit case-key fault injection; nonpublishing probes only")
    args = parser.parse_args()
    environment = {**os.environ, "CODEX_VISUAL_FAIL_CASE": args.fail_case}
    binary = build_fixture()
    for suite in SCRIPTS[args.suite]:
        run(suite, args.output / suite, binary, environment)


if __name__ == "__main__":
    main()
