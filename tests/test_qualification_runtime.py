from copy import deepcopy
from hashlib import sha256
from io import BytesIO
from pathlib import Path
import stat
import subprocess
import tarfile
from types import SimpleNamespace
from zipfile import ZipFile

import pytest

from release_tooling_support import load_tool

runtime = load_tool("qualification_runtime")
archive = load_tool("release.runtime_archive")
policy = load_tool("release.policy")
probe = load_tool("check_qualification_runtime")
runtime_proof = load_tool("release.runtime_proof")
producer = runtime.producer_record(77, 2, "a" * 40)
inputs = {"target": "macos-package", "image": "pinned", "prefix": "/station/install",
    "builder": "trusted", "toolchain": "pinned", "sources": ["pinned"], "abi": "supported"}


@pytest.fixture
def bundle(tmp_path):
    install = tmp_path / "producer" / "install"
    binary = install / "bin" / "python3.13"
    binary.parent.mkdir(parents=True)
    binary.write_bytes(b"runtime fixture")
    binary.chmod(0o755)
    binary.with_name("python3").symlink_to(binary.name)
    destination = tmp_path / "runtime.tar.gz"
    archive.pack(install, destination, inputs, producer)
    return destination.read_bytes()


def test_dependency_archive_restores_exact_modes_and_links(bundle, tmp_path):
    restored = archive.unpack(bundle, tmp_path / "consumer", inputs, producer)
    binary = restored / "bin" / "python3.13"
    assert binary.read_bytes() == b"runtime fixture"
    assert stat.S_IMODE(binary.stat().st_mode) == 0o755
    assert binary.with_name("python3").readlink() == Path(binary.name)


@pytest.mark.parametrize("field", inputs)
def test_changed_runtime_inputs_rejected_before_install(bundle, tmp_path, field):
    destination = tmp_path / "consumer"
    with pytest.raises(ValueError, match="Runtime inputs or producer changed"):
        archive.unpack(bundle, destination, {**inputs, field: "different"}, producer)
    assert not destination.exists()


def rewrite_archive(bundle, change):
    output = BytesIO()
    with tarfile.open(fileobj=BytesIO(bundle), mode="r:gz") as original:
        members = [(member, original.extractfile(member).read() if member.isfile() else b"")
            for member in original]
    with tarfile.open(fileobj=output, mode="w:gz") as revised:
        for member, content in change(members):
            revised.addfile(member, BytesIO(content))
    return output.getvalue()


@pytest.mark.parametrize(("name", "kind", "link"), [
    ("../escape", tarfile.REGTYPE, ""),
    ("/absolute", tarfile.REGTYPE, ""),
    ("install/bin/extra", tarfile.SYMTYPE, "../../outside"),
    ("install/bin/python3.13", tarfile.REGTYPE, ""),
    ("install/bin/Python3.13", tarfile.REGTYPE, ""),
    ("install/bin/extra", tarfile.LNKTYPE, "install/bin/python3.13"),
    ("install/bin/extra", tarfile.FIFOTYPE, ""),
    ("install/bin/python3/unexpected", tarfile.REGTYPE, ""),
])
def test_invalid_runtime_paths_and_entry_types(bundle, tmp_path, name, kind, link):
    def add(members):
        invalid = tarfile.TarInfo(name)
        invalid.type, invalid.linkname = kind, link
        return [*members, (invalid, b"")]

    staging = tmp_path / "consumer"
    with pytest.raises(ValueError):
        archive.unpack(rewrite_archive(bundle, add), staging, inputs, producer)
    assert not staging.exists()


@pytest.mark.parametrize("change", ["file", "mode", "extra"])
def test_inventory_rejects_modified_install_tree_even_with_valid_structure(bundle, tmp_path, change):
    def modify(members):
        for member, data in members:
            if member.name == "install/bin/python3.13":
                if change == "file":
                    data = b"x" * len(data)
                if change == "mode":
                    member.mode = 0o644
            yield member, data
        if change == "extra":
            yield tarfile.TarInfo("install/bin/extra"), b""

    with pytest.raises(ValueError, match="inventory differs"):
        archive.unpack(rewrite_archive(bundle, modify), tmp_path / "consumer", inputs, producer)


class ArtifactAPI(runtime.GitHub):
    def __init__(self, bundle):
        super().__init__()
        output = BytesIO()
        with ZipFile(output, "w") as payload:
            payload.writestr(runtime.BUNDLE, bundle)
        self.body = output.getvalue()
        self.digest = sha256(self.body).hexdigest()
        self.pin = f"99:{self.digest}"
        self.metadata = {"id": 99, "name": runtime.artifact_name("macos-package", producer, policy.fingerprint(inputs)),
            "expired": False, "digest": "sha256:" + self.digest, "size_in_bytes": len(self.body),
            "workflow_run": {"id": 77, "head_sha": "a" * 40, "repository_id": 123, "head_repository_id": 123}}
        self.run_data = {"id": 77, "path": runtime.PRODUCER, "head_branch": "main", "event": "workflow_dispatch",
            "head_sha": "a" * 40, "head_repository": {"id": 123},
            "repository": {"id": 123, "full_name": policy.REPOSITORY}, "status": "completed",
            "conclusion": "success", "run_attempt": 2}
        self.requested_bytes = False

    def raw(self, endpoint):
        routes = {f"{self.prefix}/actions/artifacts/99": policy.canonical(self.metadata),
            f"{self.prefix}/actions/runs/77": policy.canonical(self.run_data)}
        if endpoint == f"{self.prefix}/actions/artifacts/99/zip":
            self.requested_bytes = True
            return self.body
        return routes[endpoint]


@pytest.mark.parametrize("defect", ["wrong-pin", "expired", "cross-platform", "failed", "foreign",
    "stale-attempt", "stale-inputs", "oversized", "tampered"])
def test_only_exact_successful_independently_pinned_producer_is_downloaded(bundle, defect):
    api = ArtifactAPI(bundle)
    pin, target = api.pin, "macos-package"
    if defect == "wrong-pin":
        pin = f"99:{'e' * 64}"
    elif defect == "expired":
        api.metadata["expired"] = True
    elif defect == "cross-platform":
        target = "linux-core"
    elif defect == "failed":
        api.run_data["conclusion"] = "failure"
    elif defect == "foreign":
        api.run_data["head_repository"]["id"] = 124
    elif defect == "stale-attempt":
        api.run_data["run_attempt"] += 1
    elif defect == "stale-inputs":
        api.metadata["name"] = runtime.artifact_name("macos-package", producer, "0" * 64)
    elif defect == "oversized":
        api.metadata["size_in_bytes"] = policy.MAX_ARCHIVE + 1
    elif defect == "tampered":
        api.body = api.body[:-1] + b"x"
    with pytest.raises(ValueError):
        runtime.download(api, target, pin, 123, policy.fingerprint(inputs))
    assert api.requested_bytes == (defect == "tampered")


def test_runtime_context_requires_exact_tracked_source(monkeypatch):
    source = "a" * 40
    for key, value in {
        "GITHUB_ACTIONS": "true",
        "GITHUB_REPOSITORY": policy.REPOSITORY,
        "GITHUB_REF": "refs/heads/main",
        "GITHUB_EVENT_NAME": "workflow_dispatch",
        "GITHUB_WORKFLOW_REF": f"{policy.REPOSITORY}/{runtime.PRODUCER}@refs/heads/main",
        "GITHUB_WORKFLOW_SHA": source,
        "GITHUB_SHA": source,
    }.items():
        monkeypatch.setenv(key, value)
    monkeypatch.setenv("GH_TOKEN", "private-test-token")
    monkeypatch.setattr(runtime.subprocess, "check_output", lambda *args, **kwargs: source)
    calls = []

    def check(command, **kwargs):
        assert "GH_TOKEN" not in kwargs["env"]
        assert command[-len(runtime.INPUT_FILES):] == list(runtime.INPUT_FILES)
        calls.append(command[1])

    monkeypatch.setattr(runtime.subprocess, "run", check)
    runtime.qualified_context(runtime.PRODUCER)
    assert calls == ["ls-files", "diff"]
    monkeypatch.setattr(runtime.subprocess, "check_output", lambda *args, **kwargs: "b" * 40)
    with pytest.raises(ValueError, match="checkout differs"):
        runtime.qualified_context(runtime.PRODUCER)


def test_linux_bootstrap_path_keeps_only_private_setup_python_library(tmp_path, monkeypatch):
    prefix = tmp_path / "toolcache" / "Python" / "3.13.16" / "x64"
    executable = prefix / "bin/python3.13"
    library = prefix / "lib/libpython3.13.so.1.0"
    for path in (executable, library):
        path.parent.mkdir(parents=True)
        path.touch()
    monkeypatch.setattr(runtime.sys, "platform", "linux")
    monkeypatch.setattr(runtime.sys, "base_prefix", str(prefix))
    monkeypatch.setattr(runtime.sys, "executable", str(executable))
    monkeypatch.setattr(runtime.sysconfig, "get_config_var", lambda _: library.name)
    monkeypatch.setenv("LD_LIBRARY_PATH", f"/foreign:{library.parent}")
    monkeypatch.setenv("GH_TOKEN", "private-test-token")
    monkeypatch.setenv("DYLD_LIBRARY_PATH", "/unrelated")
    env = runtime.build_environment()
    assert not ({"LD_LIBRARY_PATH", "GH_TOKEN", "DYLD_LIBRARY_PATH"} & env.keys())
    assert runtime.bootstrap_environment(env)["LD_LIBRARY_PATH"] == str(library.parent)
    candidate = tmp_path / "candidate"
    checks = []

    def run(command, **kwargs):
        assert command[0] == str(executable) and "--isolate-bootstrap-linkage" in command
        assert kwargs["env"]["LD_LIBRARY_PATH"] == str(library.parent)
        assert "GH_TOKEN" not in kwargs["env"]
        checks.append("builder")

    def verify(root, environment):
        assert root == candidate and "LD_LIBRARY_PATH" not in environment
        checks.append("candidate")

    monkeypatch.setattr(runtime.subprocess, "run", run)
    monkeypatch.setattr(runtime, "verify_runtime", verify)
    runtime.fresh_build(candidate, env)
    assert checks == ["builder", "candidate"]
    library.unlink()
    foreign = tmp_path / library.name
    foreign.touch()
    library.symlink_to(foreign)
    assert "LD_LIBRARY_PATH" not in runtime.bootstrap_environment(env)


def test_linux_runtime_verification_uses_only_the_candidate_library_path(tmp_path, monkeypatch):
    monkeypatch.setattr(runtime.sys, "platform", "linux")
    original = {"LD_LIBRARY_PATH": "/bootstrap/lib", "TMPDIR": str(tmp_path)}
    root = tmp_path / "candidate"

    def check(command, **kwargs):
        assert command[:3] == [str(root / "install/bin/python3.13"), "-I", "-B"]
        assert kwargs["env"]["LD_LIBRARY_PATH"] == str(root / "install/lib")
        assert Path(command[-1]).parent.is_dir()

    monkeypatch.setattr(runtime.subprocess, "run", check)
    runtime.verify_runtime(root, original)
    assert original["LD_LIBRARY_PATH"] == "/bootstrap/lib"
    assert not list(tmp_path.iterdir())


def test_failed_probe_names_only_the_last_recognized_check(tmp_path, monkeypatch):
    monkeypatch.setattr(runtime.sys, "platform", "linux")

    def fail(command, **kwargs):
        assert kwargs["capture_output"]
        raise subprocess.CalledProcessError(1, command,
            output=b"probe: python-abi\nprobe: _bz2\nprobe: not-a-check\n",
            stderr=b"untrusted process output")

    monkeypatch.setattr(runtime.subprocess, "run", fail)
    with pytest.raises(subprocess.CalledProcessError) as caught:
        runtime.verify_runtime(tmp_path, {})
    assert caught.value.__notes__ == ["Private runtime verification failed at _bz2"]


@pytest.mark.parametrize("target", ["linux-core", "macos-package"])
def test_native_build_fingerprint_ignores_run_local_path_shims(target, tmp_path, monkeypatch):
    os_name, machine = runtime.TARGETS[target]
    monkeypatch.setattr(runtime.sys, "platform", os_name)
    monkeypatch.setattr(runtime.platform, "machine", lambda: machine)
    monkeypatch.setattr(runtime.platform, "libc_ver", lambda: ("glibc", "fixture"))
    monkeypatch.setattr(runtime.platform, "mac_ver", lambda: ("fixture", (), machine))
    for field in ("ImageOS", "ImageVersion", "RUNNER_ARCH", "RUNNER_OS"):
        monkeypatch.setenv(field, "same-image")
    tool = tmp_path / "compiler"
    tool.write_bytes(b"compiler")
    monkeypatch.setattr(runtime.shutil, "which", lambda name, *, path: str(tool))
    package_version = "1"

    def version(command, **kwargs):
        if command[0] == "dpkg-query":
            assert command[1:] == ["-W", "libffi-dev", "libbz2-dev", "zlib1g-dev"]
            return package_version
        return "version"

    monkeypatch.setattr(runtime.subprocess, "check_output", version)
    candidate = tmp_path / "stable-checkout"

    def fingerprint_for(role):
        monkeypatch.setenv("TMPDIR", f"/runner/{role}/tmp")
        monkeypatch.setenv("PATH", f"/runner/{role}/tmp/action-bin:/system-bin")
        env = runtime.build_environment()
        assert f"/runner/{role}/" not in env["PATH"]
        return policy.fingerprint(runtime.identity(target, candidate, env))

    assert fingerprint_for("producer") == fingerprint_for("consumer")
    prior = fingerprint_for("producer")
    package_version = "2"
    assert (prior != fingerprint_for("consumer")) == (target == "linux-core")
    prior = fingerprint_for("producer")
    tool.write_bytes(b"changed compiler")
    assert prior != fingerprint_for("consumer")


@pytest.mark.parametrize(("target", "missing"), [
    ("linux", "_ctypes"), ("linux", "_bz2"), ("linux", "_posixshmem"), ("darwin", "_scproxy"),
])
def test_runtime_capability_probe_requires_native_modules(target, missing, tmp_path, monkeypatch):
    monkeypatch.setattr(probe.sys, "platform", target)

    def import_module(name):
        if name == missing:
            raise ModuleNotFoundError(name)
        return SimpleNamespace(__spec__=SimpleNamespace(origin=str(tmp_path / "lib" / name)))

    monkeypatch.setattr(probe, "import_module", import_module)
    with pytest.raises(ModuleNotFoundError, match=missing):
        probe.check_modules(tmp_path)


@pytest.mark.parametrize("mode", ["unconfigured", "restored", "invalid-archive", "bad-gzip", "bad-linkage"])
def test_restore_check_and_clean_fallback(bundle, tmp_path, monkeypatch, mode):
    api = ArtifactAPI(b"not a gzip archive" if mode == "bad-gzip" else bundle)
    root = tmp_path / "consumer"
    work = []
    expected = deepcopy(inputs)
    if mode == "invalid-archive":
        expected["image"] = "different"
        api.metadata["name"] = runtime.artifact_name("macos-package", producer, policy.fingerprint(expected))
    monkeypatch.setenv("GITHUB_REPOSITORY_ID", "123")
    monkeypatch.setattr(runtime, "GitHub", lambda: api)
    monkeypatch.setattr(runtime, "qualified_context", lambda _: None)
    monkeypatch.setattr(runtime, "identity", lambda *args: expected)

    def verify(path, env):
        assert path == root and (root / "install/bin/python3.13").exists()
        work.append("verify")
        if mode == "bad-linkage":
            raise RuntimeError("linked library differs")

    def build(path, env):
        assert path == root and not path.exists()
        path.mkdir()
        work.append("build")

    monkeypatch.setattr(runtime, "verify_runtime", verify)
    monkeypatch.setattr(runtime, "fresh_build", build)
    result = runtime.prepare("macos-package", root, "" if mode == "unconfigured" else api.pin, {})
    if mode == "restored":
        assert work == ["verify"]
        assert result["mode"] == "restored"
        assert result["artifact_sha256"] == api.digest and result["producer"] == producer
    else:
        assert work == (["verify", "build"] if mode == "bad-linkage" else ["build"])
        assert result["mode"] == "built"
        assert not (root / "install").exists()
        files = {runtime_proof.RUNTIME_EVIDENCE: runtime_proof.file_identity(policy.canonical(result))}
        assert runtime_proof.validate_evidence("package-darwin-arm64", result, {"run": 70}, files) == result
        if mode == "bad-gzip":
            assert result["reason"] == "archive-inputs-or-inventory/ReadError"
    assert not list(tmp_path.glob("runtime-staging-*"))


@pytest.mark.parametrize(("error", "fallback"), [
    (subprocess.CalledProcessError(1, "gh", stderr=b"gh: Not Found (HTTP 404)\n"), True),
    (subprocess.CalledProcessError(1, "gh", stderr=b"gh: authentication required (HTTP 401)"), False),
    (subprocess.CalledProcessError(1, "gh", stderr=b"gh: Bad Gateway (HTTP 502)"), False),
    (subprocess.TimeoutExpired("gh", 90), False),
])
def test_missing_artifact_can_rebuild_but_transport_outage_stops(error, fallback, tmp_path, monkeypatch):
    monkeypatch.setenv("GITHUB_REPOSITORY_ID", "123")
    monkeypatch.setattr(runtime, "qualified_context", lambda _: None)
    monkeypatch.setattr(runtime, "identity", lambda *args: inputs)
    root = tmp_path / "consumer"

    def download(*args):
        raise error

    def build(path, env):
        assert fallback and not path.exists()
        path.mkdir()

    monkeypatch.setattr(runtime, "download", download)
    monkeypatch.setattr(runtime, "fresh_build", build)
    if fallback:
        assert runtime.prepare("macos-package", root, "pin", {})["mode"] == "built"
    else:
        with pytest.raises(type(error)) as failure:
            runtime.prepare("macos-package", root, "pin", {})
        assert failure.value is error
        assert not root.exists()


def test_host_package_tools_are_checked_independently_of_runtime_fallback(monkeypatch):
    def which(name, *, path):
        assert path == runtime.SYSTEM_PATH
        return None if name == "otool" else f"/usr/bin/{name}"

    monkeypatch.setattr(runtime.shutil, "which", which)
    runtime.require_package_tools("linux-core", {"PATH": runtime.SYSTEM_PATH})
    with pytest.raises(ValueError, match="Missing macOS package tools: otool"):
        runtime.require_package_tools("macos-package", {"PATH": runtime.SYSTEM_PATH})


def test_clean_build_network_failure_propagates_without_retry(tmp_path, monkeypatch):
    attempts = []
    error = subprocess.CalledProcessError(1, "clean-builder")

    def build(root, env):
        attempts.append(root)
        raise error

    monkeypatch.setattr(runtime, "fresh_build", build)
    root = tmp_path / "consumer"
    with pytest.raises(subprocess.CalledProcessError) as failure:
        runtime.prepare("macos-package", root, "", {})
    assert failure.value is error and attempts == [root]
