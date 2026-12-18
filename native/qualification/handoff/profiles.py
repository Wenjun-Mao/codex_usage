"""Hermetic, sequential writer processes. Only synthetic test profiles are admitted."""

import hashlib
import json
import os
import platform
import shutil
import signal
import subprocess
import sys
import tempfile
import zipfile
from contextlib import contextmanager
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
SOURCE = REPO / "src"
PYTHON = REPO / (".venv/Scripts/python.exe" if os.name == "nt" else ".venv/bin/python")
PIN = os.environ.get("NATIVE_QUALIFY_RELEASE_SHA256")
BUILD = "debug" if PIN is None else "release"
NATIVE = REPO / "native/target" / BUILD / "codex-usage-agent"
COMMIT = "4562d4c8ac5e938be2ea3f571a41bb52250164cb"
PUBLIC = REPO / "output/releases/2.14.0-repair-process/public"
VSIX = {
    "darwin-arm64": "ee30249f880d25df2b957f8192826864022e128dc1e77d18218a4178c597e9fa",
    "win32-x64": "73ffdef45a0dbfcc27f238feccc70de68c6da0c9642a3e656ebbdbc6439a0655",
}
MEMBER = "extension/bin/darwin-arm64/codex-usage-agent"


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def package(target):
    return PUBLIC / f"official-{target}.vsix"


def identities(official):
    # Check working bytes, not HEAD, before importing any product module.
    manifest = subprocess.check_output(
        ["/usr/bin/git", "ls-tree", "-r", COMMIT, "src"],
        cwd=REPO,
        env={"GIT_NO_LAZY_FETCH": "1", "GIT_CONFIG_NOSYSTEM": "1"},
        text=True,
    )
    tracked = set()
    for line in manifest.splitlines():
        info, name = line.split("\t")
        path = REPO / name
        data = path.read_bytes()
        blob = hashlib.sha1(f"blob {len(data)}\0".encode() + data).hexdigest()
        if path.is_symlink() or blob != info.split()[2]:
            raise ValueError("source is not frozen")
        tracked.add(path)
    if not tracked or set(SOURCE.rglob("*.py")) - tracked:
        raise ValueError("unexpected source inventory")
    result = {"source": COMMIT, "native": sha(NATIVE), "python": sha(PYTHON)}
    if PIN is not None and (NATIVE.is_symlink() or result["native"] != PIN):
        raise ValueError("wrong release collector")
    if official:
        if (sys.platform, platform.machine()) != ("darwin", "arm64"):
            raise ValueError("official execution requires Mac ARM64")
        for target, expected in VSIX.items():
            if sha(package(target)) != expected:
                raise ValueError("wrong official artifact")
        result["packages"] = VSIX
    return result


@contextmanager
def pinned(identity, *, official=False):
    # Official Mac extraction is per profile, inside Profile.capture().
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="usage-binary-") as name:
        exe = Path(name).resolve() / NATIVE.name
        shutil.copyfile(NATIVE, exe)
        exe.chmod(0o500)
        if sha(exe) != identity:
            raise ValueError("native changed before pin")
        try:
            yield exe
        finally:
            if sha(exe) != identity:
                raise ValueError("private native changed")


@contextmanager
def profile(native):
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="usage-proof-") as name:
        root = Path(name).resolve(strict=True)
        root.chmod(0o700)
        marker = root / ".codex-usage-sandbox"
        marker.write_bytes(b"codex-usage-test-v1\n")
        marker.chmod(0o600)
        yield Profile(root, native)


class Profile:
    def __init__(self, root, native):
        self.native = native
        self.root = root
        self.home = root / "codex"
        self.db = self.home / ".codex-usage/usage-ledger.sqlite3"
        for folder in (
            "home",
            "codex/sessions",
            "codex/archived_sessions",
            "settings",
            "tmp",
        ):
            (root / folder).mkdir(mode=0o700, parents=True)
        self.env = {
            "HOME": str(root / "home"),
            "CODEX_HOME": str(self.home),
            "CODEX_USAGE_DATA_DIR": str(root / "settings"),
            "CODEX_CLI_PATH": str(root / "probe-disabled"),
            "CODEX_USAGE_NATIVE_SANDBOX": str(root),
            "TMPDIR": str(root / "tmp"),
            "PATH": str(root / "empty"),
            "TZ": "UTC",
            "PYTHONNOUSERSITE": "1",
            "PYTHONDONTWRITEBYTECODE": "1",
            "PYTHONPYCACHEPREFIX": str(root / "pycache"),
        }

    def execute(self, args, *, source=False, busy=False):
        env = self.env.copy()
        if source:
            env["PYTHONPATH"] = str(SOURCE)
        with subprocess.Popen(
            args,
            env=env,
            cwd=self.root,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            start_new_session=os.name != "nt",
        ) as child:
            try:
                out, err = child.communicate(timeout=40)
            except BaseException:
                if child.poll() is None:
                    if os.name == "nt":
                        subprocess.run(
                            [
                                Path(env["SystemRoot"]) / "System32/taskkill.exe",
                                "/PID",
                                str(child.pid),
                                "/T",
                                "/F",
                            ],
                            stdin=subprocess.DEVNULL,
                            capture_output=True,
                            timeout=10,
                        )
                        child.kill()
                    else:
                        os.killpg(child.pid, signal.SIGKILL)
                child.communicate()
                raise
            if busy:
                if child.returncode != 2 or b"already running" not in err:
                    raise AssertionError("busy owner not refused explicitly")
            elif child.returncode:
                fingerprint = hashlib.sha256(err).hexdigest()[:12]
                raise RuntimeError(
                    f"writer exit {child.returncode}, stderr digest {fingerprint}"
                )
        return out

    def capture(self, writer, *, busy=False):
        if writer == "P":
            command = [PYTHON, "-B", "-m", "codex_usage.agent_main"]
        elif writer == "N":
            command = [self.native]
        elif writer == "V":
            # Never install or modify the pinned archive. Only extract its one-file agent.
            exe = self.root / "codex-usage-agent"
            if not exe.exists():
                with package("darwin-arm64").open("rb") as raw:
                    if (
                        hashlib.file_digest(raw, "sha256").hexdigest()
                        != VSIX["darwin-arm64"]
                    ):
                        raise ValueError("wrong VSIX")
                    with zipfile.ZipFile(raw) as archive:
                        exe.write_bytes(archive.read(MEMBER))
                exe.chmod(0o500)
            command = [exe]
        else:
            raise ValueError("unrecognized writer")
        self.execute([*command, "--capture-once"], source=writer == "P", busy=busy)

    def repair(self, key):
        # Frozen one-shot exits before its background queue drains. Exercise the
        # actual single-slice installer only on the quiescent source arm.
        self.execute(
            [
                PYTHON,
                "-B",
                "-c",
                """
import os, sys
from pathlib import Path
from filelock import FileLock
from codex_usage.agent_paths import ledger_database_path, agent_lock_path
from codex_usage.agent_rebuild import rebuild_stale_source_slice, stale_source_keys
from codex_usage.cache_refresh_lock import acquire_cache_refresh_lock
home = Path(os.environ["CODEX_HOME"])
db = ledger_database_path(home)
with FileLock(agent_lock_path(home), timeout=0), acquire_cache_refresh_lock(db, timeout=0):
    if stale_source_keys(db) != (sys.argv[1],):
        raise ValueError("unexpected repair set")
    if not rebuild_stale_source_slice(home, sys.argv[1], max_bytes=1048576).complete:
        raise ValueError("incomplete repair")
""",
                key,
            ],
            source=True,
        )

    def coverage(self):
        # Exercise the released reader on each closed ledger, including native-created ones.
        out = self.execute(
            [
                PYTHON,
                "-B",
                "-c",
                """
import json, os
from pathlib import Path
from codex_usage.agent_paths import ledger_database_path
from codex_usage.ledger_queries import load_ledger_status
c = load_ledger_status(ledger_database_path(Path(os.environ['CODEX_HOME']))).coverage
print(json.dumps([c.complete,c.history_gap_sources,c.stale_sources,c.pending_files]))
""",
            ],
            source=True,
        )
        return json.loads(out)
