"""Refresh the listing only after validating its synthetic Rust/VS Code captures."""
import argparse
import os
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory

from release.policy import ROOT
from run_visual_suite import run
from verification.fixture import build_fixture


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Do not change tracked images")
    parser.add_argument("--output", type=Path, help="Keep the synthetic verification and images")
    args = parser.parse_args()
    with TemporaryDirectory() as raw:
        target = args.output or Path(raw)
        run("screenshots", target, build_fixture(), os.environ.copy())
        if not args.check:
            listing = ROOT / "docs/marketplace"
            for name in ("storage", "speed-day", "speed-night", "usage-day-wide", "usage-day-narrow",
                         "usage-night-wide", "usage-night-narrow"):
                filename = f"extension-{name}-synthetic.png"
                shutil.copyfile(target / filename, listing / filename)
            shutil.copyfile(target / "extension-usage-night-wide-synthetic.png",
                            listing / "extension-usage-synthetic.png")


if __name__ == "__main__":
    main()
