"""Build or restore an independently pinned dependency runtime for qualification."""
import argparse
from dataclasses import asdict
from hashlib import file_digest
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import sysconfig
from tarfile import TarError
from tempfile import TemporaryDirectory
from time import monotonic
from zipfile import BadZipFile
from zlib import error as CompressionError

from check_qualification_runtime import COMMON_MODULES, PLATFORM_MODULES
from release.github import GitHub
from release.policy import MAX_ARCHIVE, REPOSITORY, ROOT, canonical, digest, fingerprint, positive, require
from release.runtime_archive import pack, unpack
from release.runtime_proof import PRODUCER_WORKFLOW
from runtime_sources import OPENSSL, PYTHON, SQLITE

PRODUCER = PRODUCER_WORKFLOW
CONSUMER = ".github/workflows/package-vsix.yml"
TARGETS = {"linux-core": ("linux", "x86_64"), "macos-package": ("darwin", "arm64")}
BUNDLE = "runtime.tar.gz"
RUNTIME_DIRECTORY = "build/sqlite-runtime-qualified"
INPUT_FILES = (PRODUCER, CONSUMER, ".github/actions/qualification-tools/action.yml",
    "scripts/qualification_runtime.py", "scripts/release/runtime_archive.py", "scripts/release/runtime_proof.py",
    "scripts/build_sqlite_runtime.py", "scripts/runtime_sources.py", "scripts/check_sqlite_runtime.py",
    "scripts/check_qualification_runtime.py",
    "src/codex_usage/sqlite_runtime.py")
SYSTEM_PATH = "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
MAC_PACKAGE_TOOLS = ("codesign", "install_name_tool", "lipo", "otool")
REUSE_ERRORS = (OSError, EOFError, KeyError, TypeError, ValueError, TarError, BadZipFile,
    CompressionError, RuntimeError, subprocess.SubprocessError)


def file_sha(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def build_environment():
    keys = ("HOME", "TMPDIR", "TMP", "TEMP", "DEVELOPER_DIR",
        "SSL_CERT_FILE", "SSL_CERT_DIR")
    path = f"/opt/homebrew/bin:/opt/homebrew/sbin:{SYSTEM_PATH}" if sys.platform == "darwin" else SYSTEM_PATH
    return {**{key: os.environ[key] for key in keys if key in os.environ},
        "PATH": path, "LC_ALL": "C", "PYTHONDONTWRITEBYTECODE": "1"}


def bootstrap_environment(env):
    clean = {key: value for key, value in env.items() if key != "LD_LIBRARY_PATH"}
    if sys.platform != "linux":
        return clean
    prefix = Path(sys.base_prefix).resolve()
    directory = prefix / "lib"
    soname = sysconfig.get_config_var("INSTSONAME")
    if (Path(sys.executable).resolve().parent == prefix / "bin"
            and isinstance(soname, str) and re.fullmatch(r"libpython3\.13\.so(?:\.[0-9]+)*", soname)
            and directory.resolve() == directory):
        library = (directory / soname).resolve()
        if library.parent == directory and library.is_file():
            clean["LD_LIBRARY_PATH"] = str(directory)
    return clean


def require_package_tools(target, env):
    if target == "macos-package":
        missing = [name for name in MAC_PACKAGE_TOOLS if not shutil.which(name, path=env["PATH"])]
        require(not missing, "Missing macOS package tools: " + ", ".join(missing))


def qualified_context(workflow):
    require(os.environ.get("GITHUB_ACTIONS") == "true" and os.environ.get("GITHUB_REPOSITORY") == REPOSITORY
        and os.environ.get("GITHUB_REF") == "refs/heads/main" and os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch"
        and os.environ.get("GITHUB_WORKFLOW_REF") == f"{REPOSITORY}/{workflow}@refs/heads/main"
        and os.environ.get("GITHUB_WORKFLOW_SHA") == os.environ.get("GITHUB_SHA"),
        "Runtime reuse requires a trusted main dispatch")
    env = build_environment()
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, env=env, text=True, timeout=15).strip()
    require(head == os.environ["GITHUB_SHA"], "Runtime checkout differs from declared source")
    for command in (["git", "ls-files", "--error-unmatch", "--", *INPUT_FILES],
                    ["git", "diff", "--exit-code", "HEAD", "--", *INPUT_FILES]):
        subprocess.run(command, cwd=ROOT, env=env, check=True, capture_output=True, timeout=15)


def identity(target, root, env):
    require((sys.platform, platform.machine()) == TARGETS[target], "Wrong runtime platform or architecture")
    image = {key: os.environ.get(key) for key in ("ImageOS", "ImageVersion", "RUNNER_ARCH", "RUNNER_OS")}
    require(all(image.values()), "Runner image identity is incomplete")
    tools = {}
    for name in ("cc", "make", "ar", "ranlib", "ld", "as", "perl", "sh", "nm", "strip"):
        path = shutil.which(name, path=env["PATH"])
        require(path is not None, "Missing runtime toolchain command")
        resolved = Path(path).resolve(strict=True)
        tools[name] = {"path": str(resolved), "sha256": file_sha(resolved)}
    commands = [["cc", "--version"]]
    if target == "macos-package":
        commands += [["xcodebuild", "-version"], ["xcrun", "--show-sdk-path"], ["xcrun", "--show-sdk-version"]]
    elif target == "linux-core":
        commands.append(["dpkg-query", "-W", "libffi-dev", "libbz2-dev", "zlib1g-dev"])
    tool_versions = [subprocess.check_output(command, env=env, text=True, timeout=15).strip()
        for command in commands]
    return {"target": target, "image": image, "platform": [sys.platform, platform.machine()],
        "host_abi": list(platform.libc_ver()) if target == "linux-core" else platform.mac_ver()[0],
        "prefix": str(root / "install"), "toolchain": tools, "tool_versions": tool_versions,
        "build_selectors": {key: env.get(key) for key in ("PATH", "DEVELOPER_DIR", "LC_ALL")},
        "sources": [asdict(source) for source in (SQLITE, PYTHON, OPENSSL)],
        "builder": {name: file_sha(ROOT / name) for name in INPUT_FILES}}


def producer_record(run, attempt, source):
    require(re.fullmatch(r"[a-f0-9]{40}", source or "") is not None, "Invalid producer source")
    return {"run": positive(run), "attempt": positive(attempt), "source": source, "workflow": PRODUCER}


def artifact_name(target, producer, input_sha):
    return f"qualification-runtime-{target}-r{producer['run']}-a{producer['attempt']}-i{input_sha}"


def download(api, target, pin, repository_id, input_sha):
    pin_parts = pin.split(":")
    require(len(pin_parts) == 2, "Malformed independent runtime pin")
    artifact_id, expected_digest = positive(pin_parts[0]), digest(pin_parts[1])
    record = api.json(f"{api.prefix}/actions/artifacts/{artifact_id}")
    require(record.get("expired") is False and record.get("digest") == "sha256:" + expected_digest,
        "Expired runtime artifact or external digest mismatch")
    require(type(record.get("size_in_bytes")) is int and 0 < record["size_in_bytes"] <= MAX_ARCHIVE,
        "Runtime artifact size outside allowed bounds")
    run = api.run(record["workflow_run"]["id"])
    require(run["path"] == PRODUCER and run["head_branch"] == "main" and run["event"] == "workflow_dispatch"
        and run["repository"]["full_name"] == REPOSITORY and run["repository"]["id"] == repository_id
        and run["head_repository"]["id"] == repository_id and run["status"] == "completed"
        and run["conclusion"] == "success", "Untrusted or incomplete runtime producer")
    producer = producer_record(run["id"], run["run_attempt"], run["head_sha"])
    require(record["name"] == artifact_name(target, producer, input_sha),
        "Foreign runtime artifact target, attempt or build inputs")
    _, files = api.artifact(artifact_id, expected_digest, run)
    require(set(files) == {BUNDLE}, "Unexpected uploaded runtime files")
    return files[BUNDLE], producer, {"artifact_id": artifact_id, "artifact_sha256": expected_digest}


def verify_runtime(root, env):
    prefix = root / "install"
    env = {key: value for key, value in env.items() if key != "LD_LIBRARY_PATH"}
    if sys.platform == "linux":
        env = {**env, "LD_LIBRARY_PATH": str(prefix / "lib")}
    with TemporaryDirectory(dir=env.get("TMPDIR"), prefix="runtime-check-") as temporary:
        command = [str(prefix / "bin/python3.13"), "-I", "-B",
            str(ROOT / "scripts/check_qualification_runtime.py"), str(prefix),
            PYTHON.directory.removeprefix("Python-"), OPENSSL.directory.removeprefix("openssl-"),
            str(ROOT / "src"), str(Path(temporary) / "environment")]
        try:
            subprocess.run(command, env=env, check=True, capture_output=True, timeout=30)
        except subprocess.CalledProcessError as error:
            # Only surface the probe checkpoint, never an artifact's raw output.
            names = {*COMMON_MODULES, *PLATFORM_MODULES[sys.platform], "python-abi", "openssl", "sqlite", "offline-venv"}
            steps = re.findall(rb"^probe: ([A-Za-z0-9_.-]{1,40})$", error.stdout or b"", re.MULTILINE)
            step = next((s.decode() for s in reversed(steps) if s.decode() in names), "interpreter-startup")
            error.add_note(f"Private runtime verification failed at {step}")
            raise


def fresh_build(root, env):
    subprocess.run([sys.executable, "-B", str(ROOT / "scripts/build_sqlite_runtime.py"),
        "--isolate-bootstrap-linkage", "--output", str(root)], env=bootstrap_environment(env), check=True)
    verify_runtime(root, env)


def missing_artifact(error):
    return (isinstance(error, subprocess.CalledProcessError) and isinstance(error.stderr, bytes)
        and re.fullmatch(rb"gh: [^\r\n]* \(HTTP (?:404|410)\)", error.stderr.strip()) is not None)


def prepare(target, root, pin, env):
    started = monotonic()
    reason = "unconfigured"
    inputs = None
    if pin:
        stage = "runner-inputs"
        try:
            qualified_context(CONSUMER)
            repository_id = positive(os.environ["GITHUB_REPOSITORY_ID"])
            inputs = identity(target, root, env)
            stage = "producer-or-download"
            bundle, producer, artifact = download(GitHub(), target, pin, repository_id, fingerprint(inputs))
            stage = "archive-inputs-or-inventory"
            with TemporaryDirectory(dir=root.parent, prefix="runtime-staging-") as raw:
                staged_root = Path(raw) / "runtime"
                unpack(bundle, staged_root, inputs, producer)
                staged_root.rename(root)
            stage = "restored-runtime-check"
            try:
                verify_runtime(root, env)
            except REUSE_ERRORS:
                shutil.rmtree(root / "install")
                root.rmdir()
                raise
            return {"schema": 1, "target": target, "mode": "restored", "input_sha256": fingerprint(inputs),
                "producer": producer, **artifact, "seconds": round(monotonic() - started, 3)}
        except REUSE_ERRORS as error:
            if (stage == "producer-or-download" and isinstance(error, (OSError, subprocess.SubprocessError))
                    and not missing_artifact(error)):
                raise
            # Never print endpoint responses, archive text, environment or credentials.
            reason = f"{stage}/{type(error).__name__}"
            print(f"Runtime restore unavailable ({reason}); using clean build", flush=True)
    require(not os.path.lexists(root), "Clean runtime fallback requires a fresh root")
    fresh_build(root, env)
    return {"schema": 1, "target": target, "mode": "built", "reason": reason,
        "input_sha256": fingerprint(inputs) if inputs is not None else None,
        "seconds": round(monotonic() - started, 3)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("produce", "prepare"))
    parser.add_argument("--target", required=True, choices=TARGETS)
    parser.add_argument("--output", required=True, type=Path, help="Producer bundle or consumer evidence")
    args = parser.parse_args()
    require((sys.platform, platform.machine()) == TARGETS[args.target], "Wrong native platform")
    root = ROOT / RUNTIME_DIRECTORY
    require(not os.path.lexists(root) and root.parent.resolve() == root.parent and not root.parent.is_symlink(),
        "Qualification runtime requires a fresh canonical root")
    root.parent.mkdir(exist_ok=True)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    os.umask(0o022)
    env = build_environment()
    require_package_tools(args.target, env)
    if args.command == "produce":
        qualified_context(PRODUCER)
        producer = producer_record(os.environ["GITHUB_RUN_ID"], os.environ["GITHUB_RUN_ATTEMPT"], os.environ["GITHUB_SHA"])
        inputs = identity(args.target, root, env)
        fresh_build(root, env)
        pack(root / "install", args.output, inputs, producer)
        input_sha = fingerprint(inputs)
        with Path(os.environ["GITHUB_OUTPUT"]).open("a") as outputs:
            outputs.write(f"input_sha256={input_sha}\n")
        print(f"Runtime producer input SHA256: {input_sha}")
    else:
        evidence = prepare(args.target, root, os.environ.get("CODEX_USAGE_RUNTIME_ARTIFACT_PIN", ""), env)
        args.output.write_bytes(canonical(evidence))
        print(f"Qualification runtime {evidence['mode']} in {evidence['seconds']}s")


if __name__ == "__main__":
    main()
