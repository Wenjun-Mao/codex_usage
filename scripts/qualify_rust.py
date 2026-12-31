"""Exercise the isolated Rust workspace and the production-only admission path."""
import argparse
import subprocess
import sys

from build_native_agent import BUILD, MANIFEST, clean_env, rust_env
from release.native_runtime import TRIPLES
from release.native_tests import EVIDENCE, validate_native_tests
from release.policy import ROOT, canonical

WORKSPACE_FLAGS = ["--workspace", "--features", "usage-fleet/managed-export,usage-web/private-dashboard"]


def qualify(target):
    evidence = ROOT / "output/qualification" / f"package-{target}" / EVIDENCE
    evidence.parent.mkdir(parents=True, exist_ok=True)
    evidence.unlink(missing_ok=True)
    env = rust_env(target, clean_env())
    env["USAGE_LEDGER_TEST_PYTHON"] = sys.executable
    runs = {}
    for group, flags in (("workspace", WORKSPACE_FLAGS),
                         ("marketplace", ["--features", "marketplace", "--lib", "--test", "marketplace",
                                          "--test", "marketplace_boundaries"]),
                         ("upgrade", ["-p", "usage-ledger", "--features", "released-upgrade", "--test", "released_rollout"])):
        cmd = ["cargo", "test", "--locked", "--release", "--manifest-path", str(MANIFEST),
               "--target", TRIPLES[target], "--target-dir", str(BUILD), *flags,
               "--no-fail-fast", "--", "--test-threads=3", "--color=never", "--format=pretty"]
        # Only successful libtest output is retained. Compiler messages and
        # failure diagnostics remain available on the originating job.
        proc = subprocess.run(cmd, cwd=ROOT, env=env, text=True, encoding="utf-8", stdout=subprocess.PIPE)
        if proc.returncode:
            print(proc.stdout)
            proc.check_returncode()
        runs[group] = proc.stdout
    raw = canonical({"schema": 2, "target": target, "runs": runs})
    summary = validate_native_tests({EVIDENCE: raw}, target)
    evidence.write_bytes(raw)
    print(summary)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=TRIPLES)
    qualify(parser.parse_args().target)
