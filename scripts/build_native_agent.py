"""Build one production Rust collector, then qualify the exact staged executable."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

import native_notices
from release.native_runtime import EVIDENCE, RUST_VERSION, TRIPLES, lock_digest, validate_native_runtime
from release.policy import ROOT, canonical, package_version, require

MANIFEST = ROOT / "native" / "Cargo.toml"
BUILD = ROOT / "build" / "native-agent"


def clean_env():
    # Diagnostic mode must describe the production admission path. All stateful
    # checks below install their own isolated, synthetic home.
    return {key: value for key, value in os.environ.items() if not key.startswith("CODEX_USAGE_")}


def rust_env(target, env):
    result = dict(env)
    cargo_home = Path(env.get("CARGO_HOME", Path.home() / ".cargo"))
    # rustc uses the last matching prefix. Remap nested roots last.
    flags = ["--remap-path-prefix=" + str(Path.home()) + "=/builder",
             "--remap-path-prefix=" + str(ROOT) + "=/source",
             "--remap-path-prefix=" + str(cargo_home) + "=/deps"]
    if target == "win32-x64":
        flags += ["-C", "target-feature=+crt-static"]
    result.pop("RUSTFLAGS", None)
    result["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
    return result


def build(target, env):
    native_notices.verify(native_notices.inventory(native_notices.LOCK.read_bytes()), native_notices.NOTICES.read_bytes())
    triple = TRIPLES[target]
    compiler = subprocess.check_output(["rustc", "-vV"], text=True, env=env)
    require(f"release: {RUST_VERSION}" in compiler.splitlines() and
            f"host: {triple}" in compiler.splitlines(), f"Require rustc {RUST_VERSION} on {triple}")
    suffix = ".exe" if target == "win32-x64" else ""
    command = ["cargo", "build", "--locked", "--release", "--manifest-path", str(MANIFEST),
               "--target", triple, "--target-dir", str(BUILD), "--features", "marketplace",
               "--bin", "codex-usage-agent"]
    subprocess.run(command, check=True, cwd=ROOT, env=rust_env(target, env))
    return BUILD / triple / "release" / ("codex-usage-agent" + suffix)


def inspect(exe, target, env):
    image = json.loads(subprocess.check_output(
        ["node", str(ROOT / "native/packaging/release.cjs"), target, str(exe)], env=env, timeout=60))
    subprocess.run([str(exe), "--help"], stdout=subprocess.DEVNULL, check=True, env=env, timeout=30)
    engine = json.loads(subprocess.check_output([str(exe), "--sqlite-runtime"], env=env, timeout=30))
    data = canonical({**image, "target": target, "contract": "native-runtime-v1", "rustc": RUST_VERSION,
                      "triple": TRIPLES[target], "cargo_lock_sha256": lock_digest(), "engine": engine})
    validate_native_runtime({EVIDENCE: data}, {"target": target, "version": package_version(),
                            "collector_sha256": sha256(exe.read_bytes()).hexdigest()})
    return data


def qualify(target):
    require((target, sys.platform, platform.machine().lower()) in {
            ("darwin-arm64", "darwin", "arm64"), ("win32-x64", "win32", "amd64")},
            "Build and verify on the intended platform")
    env = clean_env()
    triple = TRIPLES[target]
    dest = ROOT / "build" / "packaged-agent" / triple
    dest.mkdir(parents=True, exist_ok=True)
    output = ROOT / "output/qualification" / ("package-" + target)
    output.mkdir(parents=True, exist_ok=True)
    artifact = build(target, env)
    name = f"codex-usage-agent-{triple}" + artifact.suffix
    # Do not promote a new executable if any check fails. A separate directory
    # keeps failed or stale receipts out of a later successful payload.
    with TemporaryDirectory(dir=dest) as raw:
        stage = Path(raw)
        exe = stage / name
        shutil.copy2(artifact, exe)
        data = inspect(exe, target, env)
        (stage / EVIDENCE).write_bytes(data)
        subprocess.run([sys.executable, "scripts/smoke-test-packaged-agent.py", "--native",
                        "--executable", str(exe), "--native-evidence", str(stage / "collector-native.json"),
                        "--wal-evidence", str(stage / "sqlite-maintenance.json")],
                       cwd=ROOT, check=True, env=env)
        require(sha256(exe.read_bytes()).hexdigest() == json.loads(data)["collector_sha256"],
                "Collector changed during verification")
        for entry in (EVIDENCE, "collector-native.json", "sqlite-maintenance.json"):
            shutil.copyfile(stage / entry, output / entry)
        exe.replace(dest / name)
    print(f"Verified {dest / name}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=TRIPLES)
    qualify(parser.parse_args().target)
