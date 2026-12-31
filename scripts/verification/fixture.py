"""Locate the test-only Cargo example, never an installed collector or downloaded program."""
import json
from pathlib import Path
import subprocess

from release.policy import ROOT


def build_fixture(target=None):
    # Ask Cargo for its artifact rather than assuming a profile, target or suffix.
    flags, environment = [], None
    if target:
        from build_native_agent import BUILD, clean_env, rust_env
        from release.native_runtime import TRIPLES
        flags = ["--release", "--target", TRIPLES[target], "--target-dir", str(BUILD)]
        environment = rust_env(target, clean_env())
    output = subprocess.check_output(["cargo", "build", "--locked", "--manifest-path",
        "native/Cargo.toml", "--features", "qualification", "--example", "qualification",
        "--message-format=json-render-diagnostics", *flags], cwd=ROOT, env=environment, text=True)
    binary, = (Path(msg["executable"]) for msg in map(json.loads, output.splitlines())
        if msg["reason"] == "compiler-artifact" and msg["executable"]
        and msg["target"]["kind"] == ["example"] and msg["target"]["name"] == "qualification")
    return binary.resolve(strict=True)


def seed(mode, home, *args):
    subprocess.run([build_fixture(), mode, *args], check=True, cwd=home.parent, timeout=45)
