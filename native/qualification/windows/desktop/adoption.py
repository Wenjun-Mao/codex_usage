"""Read-only managed writer proof. No service calls, migration or writer probes."""

from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import uuid

from artifacts import ordinary
from evidence import GUARD_SHA256, canonical, require
import windows


def selectors(profile, managed):
    root, env = profile.root, profile.env
    sandbox = root / ".codex-usage-sandbox"
    require("CODEX_USAGE_NATIVE_PROFILE" not in env
            and not os.path.lexists(root / ".codex-usage-profile"), "foreign profile")
    if managed:
        require("CODEX_USAGE_NATIVE_SANDBOX" not in env
                and not os.path.lexists(sandbox), "sandboxed release")
    else:
        require(env.get("CODEX_USAGE_NATIVE_SANDBOX") == str(root)
                and sandbox.read_bytes() == b"codex-usage-test-v1\n", "missing rehearsal sandbox")
    for key, path in {
        "CODEX_HOME": profile.home, "CODEX_USAGE_DATA_DIR": root / "settings",
        "CODEX_CLI_PATH": root / "probe-disabled", "USERPROFILE": root / "home",
        "HOME": root / "home", "APPDATA": root / "home/roaming",
        "LOCALAPPDATA": root / "home/local", "PATH": root / "empty",
    }.items():
        require(Path(env[key]) == path, "unexpected profile path")
    require(not os.path.lexists(env["CODEX_CLI_PATH"]), "unexpected CLI")
    settings = json.loads((root / "settings/settings.json").read_bytes())
    require(Path(settings["codex_home"]) == profile.home
            and settings["capture_interval_minutes"] is None, "unexpected collector settings")


def engine(profile):
    # This control only reports the selected build + environment. The database
    # receipt below independently proves which mode actually captured the data.
    reply = subprocess.run(
        [profile.native, "--sqlite-runtime"], env=profile.env, cwd=profile.root,
        creationflags=subprocess.CREATE_NO_WINDOW, stdin=subprocess.DEVNULL,
        capture_output=True, timeout=20, check=True,
    )
    info = json.loads(reply.stdout)
    require(info["managed_rollout"] is True and info["runtime"] == "rust"
            and info["collector_version"] == profile.env["DESKTOP_VERSION"],
            "non-managed collector build")


def check(db, path, managed, previous):
    external = path.with_name("usage-ledger.sqlite3.native-v3.json")
    rows = db.execute("""select key,value from ledger_meta where
        key in ('native_v3_adopted','native_v3_pending')""").fetchall()
    guards = db.execute("""select name,tbl_name,sql from sqlite_schema where
        type='trigger' and name glob 'usage_native_v3_*' order by name""").fetchall()
    if not managed:
        require(not rows and not guards and not os.path.lexists(external), "rehearsal adopted")
        return {"managed_rollout": False, "native_v3_adopted": False}, None

    require(ordinary(external).st_size <= 4096, "invalid receipt")
    raw = external.read_bytes()
    require(rows == [("native_v3_adopted", raw.decode("utf-8"))], "receipt not active")
    # Rust encodes exactly these fields in declaration order, no trailing LF.
    adoption = uuid.UUID(json.loads(raw)["adoption"])
    expected = {"version": 1, "adoption": str(adoption),
                "identity": windows.file_identity(path), "initial_revision": 0, "origin": "Fresh"}
    require(adoption.version == 4 and raw == json.dumps(expected, separators=(",", ":")).encode(),
            "not a fresh ledger or receipt identity changed")
    require(previous is None or previous == raw, "adoption replaced across restart")
    digest = hashlib.sha256(canonical(guards)).hexdigest()
    require(len(guards) == 108 and digest == GUARD_SHA256, "wrong managed writer guards")
    return {
        "managed_rollout": True, "native_v3_adopted": True,
        "native_v3_guards": len(guards), "native_v3_guard_sha256": digest,
        "adoption": "fresh" if previous is None else "reopened",
    }, raw


def audit(profile, managed, previous):
    ordinary(profile.db)
    with closing(sqlite3.connect(profile.db.as_uri() + "?mode=ro", uri=True)) as db:
        db.execute("begin")
        return check(db, profile.db, managed, previous)
