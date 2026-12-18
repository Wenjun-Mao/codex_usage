"""Run the same pinned, uninstalled VS Code desktop test locally or on Windows CI."""

import argparse
import json
import os
from pathlib import Path
import re
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "handoff"))
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import artifacts
from evidence import HOST, SCHEMA, TARGET, canonical, require, validate_hosted
from session import Journey, setup
import windows

HERE = artifacts.HERE


def parse():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--hosted", action="store_true", help="Windows hosted release producer")
    mode.add_argument("--interactive", action="store_true", help="approved manual launch")
    parser.add_argument("--vsix", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--scratch", type=Path, help="short local directory for isolated runs")
    parser.add_argument("--host-zip", type=Path, help="pinned portable Windows host ZIP")
    parser.add_argument("--sha256", help="independently retained VSIX SHA-256")
    parser.add_argument("--release", action="store_true", help="interactive: use release identity")
    options = parser.parse_args()
    if options.hosted:
        if options.scratch or options.host_zip or options.sha256 or options.release:
            parser.error("hosted mode takes only --vsix and --output")
    elif not (options.scratch and options.host_zip and options.sha256):
        parser.error("interactive mode requires --scratch, --host-zip and --sha256")
    return options


def hosted_scratch(parent):
    # TEMP may include an 8.3 account alias. Check the original path before
    # resolving its spelling so a junction cannot disappear from inspection.
    require(re.fullmatch("[a-zA-Z]:", parent.drive) and parent.is_absolute()
            and ".." not in parent.parts, "expected local runner scratch")
    for entry in [*reversed(parent.parents), parent]:
        artifacts.ordinary(entry, directory=True)
    resolved = parent.resolve(strict=True)
    require(resolved.drive.lower() == parent.drive.lower() and parent.samefile(resolved),
            "runner scratch changed")
    return resolved


def inputs(options):
    if options.hosted:
        source = os.environ["GITHUB_SHA"]
        require(re.fullmatch("[0-9a-f]{40}", source), "source commit")
        parent = hosted_scratch(Path(os.environ["RUNNER_TEMP"]))
    else:
        source = None
        parent = options.scratch.absolute()
    windows.local(parent)
    artifacts.ordinary(parent, directory=True)
    require(len(str(parent)) <= 80, "use a shorter scratch path")
    release = None
    if options.hosted or options.release:
        manifest = HERE.parents[3] / "extensions/vscode/package.json"
        release = json.loads(manifest.read_bytes())
    package = options.vsix.absolute()
    require(package.resolve(strict=True) == package and not os.path.lexists(options.output),
            "expected a regular input and a fresh output")
    pin = options.sha256 or artifacts.digest(package)
    return source, parent, release, package, pin


def run(options, state):
    state["phase"] = "interactive-desktop"
    windows.require_desktop(hosted=options.hosted)
    state["phase"] = "inputs"
    source, parent, release, package, pin = inputs(options)
    with tempfile.TemporaryDirectory(dir=parent, prefix="cu-d-") as temporary:
        stage = Path(temporary)
        artifacts.ordinary(stage, directory=True)
        root = stage / "test"
        (root / "extensions").mkdir(parents=True)
        identifier, version, files = artifacts.extension(
            package, root / "extensions/trial", pin=pin, release=release,
        )
        profile = setup(root, identifier, version, os.environ["SystemRoot"])
        state["phase"] = "editor"
        if options.hosted:
            archive = stage / "vscode.zip"
            artifacts.download(archive)
        else:
            archive = options.host_zip.absolute()
        code = artifacts.editor(archive, stage / "code")
        journey = Journey(profile, code, files, hosted=options.hosted)
        passes = []
        for step in (1, 2):
            state["step"] = step
            try:
                passes.append(journey.run(step))
            finally:
                state["phase"] = journey.phase
                if journey.observer_site:
                    state["observer_site"] = journey.observer_site
        state["phase"] = "cleanup"
        require(artifacts.digest(package) == pin, "package changed during test")
    require(not os.path.lexists(stage), "scratch tree remains")
    state["phase"] = "evidence"
    pins = dict(source_sha=source, version=version, package_sha256=pin,
                agent_sha256=files[artifacts.AGENT])
    result = {
        **pins, "schema": SCHEMA, "target": TARGET, "host": HOST,
        "mode": "hosted" if options.hosted else "interactive", "passes": passes,
        "temporary_tree_removed": True, "passed": True,
    }
    if options.hosted:
        validate_hosted(result, **pins)
    options.output.parent.mkdir(exist_ok=True, parents=True)
    with options.output.open("xb") as output:
        output.write(canonical(result))
    return result


def main():
    options = parse()
    state = {"passed": False}
    try:
        result = run(options, state)
    except Exception as exc:
        # Never relay editor stderr, command lines, descriptors or environment.
        state["error"] = type(exc).__name__
        trace = exc.__traceback__
        while trace:
            path = Path(trace.tb_frame.f_code.co_filename)
            if path.parent == HERE and trace.tb_frame.f_code.co_name != "require":
                state["site"] = f"{path.name}:{trace.tb_lineno}"
            trace = trace.tb_next
        if state["phase"] == "interactive-desktop" and isinstance(exc, ValueError):
            state["reason"] = str(exc)
        print(json.dumps(state, sort_keys=True))
        return 1
    print(canonical(result).decode("ascii"), end="")
    return 0


if __name__ == "__main__":
    sys.exit(main())
