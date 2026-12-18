"""Two VS Code launches sharing only one new synthetic profile."""

from contextlib import closing
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import time

import adoption
from artifacts import AGENT, EDITOR, HERE, PRIVATE_ID, digest, ordinary, verify
from evidence import canonical, controls, require
from profiles import Profile
import windows
from workload import INCREMENT, TASKS, Workload

COUNT = 64
OBSERVER = Path("native/qualification/windows/desktop/observer.cjs")
WEBVIEW = Path("native/editor/webview.cjs")
PHASES = {"activation", "ownership", "status", "initial-total", "append", "capture",
          "fresh-total", "finish"}


def write(path, value):
    temp = path.with_suffix(".pending")
    with temp.open("xb") as output:
        output.write(canonical(value))
    temp.rename(path)


def read(path):
    require(ordinary(path).st_size < 16_384, "oversized message")
    return json.loads(path.read_bytes())


def setup(root, identifier, version, system):
    profile = Profile(root, root / "extensions/trial" / AGENT)
    profile.managed = identifier != PRIVATE_ID
    if profile.managed:
        del profile.env["CODEX_USAGE_NATIVE_SANDBOX"]
    else:
        (root / ".codex-usage-sandbox").write_bytes(b"codex-usage-test-v1\n")
    for rel in (OBSERVER, OBSERVER.with_name("controls.cjs"), WEBVIEW):
        target = root / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(HERE.parents[3] / rel, target)
    for name in ("data/user-data/User", "data/extensions", "home/roaming", "home/local", "empty"):
        (root / name).mkdir(parents=True)
    write(root / "data/argv.json", {"enable-crash-reporter": False})
    write(root / "data/user-data/User/settings.json", {
        "codexUsage.range": "all", "codexUsage.theme": "day",
        "telemetry.telemetryLevel": "off", "workbench.enableExperiments": False,
        "workbench.startupEditor": "none", "workbench.tips.enabled": False,
        "window.restoreWindows": "none", "window.newWindowDimensions": "maximized",
        "extensions.autoUpdate": False, "extensions.autoCheckUpdates": False,
        "extensions.ignoreRecommendations": True, "update.mode": "none",
        "chat.disableAIFeatures": True, "files.hotExit": "off",
    })
    write(root / "settings/settings.json", {
        "schema_version": 1, "codex_home": str(profile.home), "timezone": "UTC",
        "capture_interval_minutes": None, "auto_project_transitions": False,
        "onboarding_complete": True,
    })
    # Profile starts with an allowlist (including a nonexistent absolute CLI).
    # Windows Rust requires a strict child of GetTempPath(), not TEMP itself.
    profile.env.update(
        SystemRoot=system, WINDIR=system, TEMP=str(root.parent), TMP=str(root.parent),
        USERPROFILE=str(root / "home"), APPDATA=str(root / "home/roaming"),
        LOCALAPPDATA=str(root / "home/local"), VSCODE_PORTABLE=str(root / "data"),
        DESKTOP_ID=identifier, DESKTOP_VERSION=version,
    )
    return profile


def arguments(root):
    return [
        "--new-window", "--skip-welcome", "--skip-release-notes", "--locale=en",
        "--disable-extensions", "--disable-updates", "--disable-telemetry",
        "--disable-background-networking", "--disable-component-update", "--disable-sync",
        "--use-inmemory-secretstorage", "--disable-gpu", "--no-first-run",
        f"--user-data-dir={root / 'data/user-data'}", f"--extensions-dir={root / 'data/extensions'}",
        f"--extensionDevelopmentPath={root / 'extensions/trial'}",
        f"--extensionTestsPath={root / OBSERVER}",
        "--remote-debugging-address=127.0.0.1", "--remote-debugging-port=0",
    ]


def contract(db, step):
    rows = db.execute("""select request_kind,ledger_revision,files_parsed,stats_json
        from capture_runs order by run_id""").fetchall()
    requests = [r[0] for r in rows]
    parsed = [r[2] for r in rows]
    require(requests == ["startup", "manual"] * step and parsed == [4, 1, 0, 1][:2*step],
            "wrong capture sequence")
    revisions = [r[1] for r in rows]
    require(all(type(r) is int and r > 0 for r in revisions)
            and revisions == sorted(revisions) and revisions[-1] > revisions[-2],
            "manual revision did not advance")
    stats = json.loads(rows[-1][3])
    require(stats["files_appended"] == 1 and stats["files_reused"] == TASKS - 1
            and stats["file_errors"] == 0, "not one clean append")
    return {"requests": requests[-2:], "parsed_files": parsed[-2:], "revisions": revisions[-2:]}


def audit(profile, workload, ui):
    ledger = workload.audit(profile)
    trusted = sum(pair[1] for pair in ledger["by_model"].values())
    require(trusted == ui["visible_tokens"][-1], "display and ledger disagree")
    with closing(sqlite3.connect(profile.db.as_uri() + "?mode=ro", uri=True)) as db:
        checked = contract(db, workload.round)
    return {**checked, "trusted_tokens": trusted, "wal_bytes": ledger["wal_bytes"]}


def ownership(trial, code, profile, ready, descriptor, portfile, executable):
    require(ordinary(portfile).st_size < 512, "debugging endpoint length")
    number, endpoint = portfile.read_text(encoding="ascii").splitlines()
    require(re.fullmatch(r"/devtools/browser/[0-9a-f-]{36}", endpoint)
            and re.fullmatch("[0-9]{4,5}", number), "debugging endpoint format")
    child, host = descriptor["pid"], ready["host"]
    require(type(child) is int and type(host) is int and len({child, host, trial.pid}) == 3
            and descriptor["parent_pid"] == host and descriptor["api_version"] == 1
            and descriptor["process_owner"] == "transient"
            and Path(descriptor["codex_home"]) == profile.home
            and executable(trial.job, child) == profile.native
            and executable(trial.job, host) == code
            and executable(trial.job, trial.pid) == code, "foreign collector or host")
    ports = (int(number), descriptor["port"])
    windows.confirm(ports, (trial.pid, child))
    return ports, endpoint


class Journey:
    def __init__(self, profile, code, files, *, hosted=False):
        self.hosted = hosted
        self.profile = profile
        self.code = code
        self.files = files
        self.root = profile.root
        self.descriptor = profile.db.with_name("agent.json")
        self.portfile = self.root / "data/user-data/DevToolsActivePort"
        self.workload = Workload(profile, COUNT)
        self.receipt = None
        self.phase = "setup"
        self.observer_site = None

    def wait(self, name, *additional):
        self.phase = name
        path = self.exchange / name
        while time.monotonic() < self.deadline:
            failure = self.exchange / "failed"
            if failure.exists():
                detail = read(failure)
                if detail["phase"] in PHASES:
                    self.phase = detail["phase"]
                if re.fullmatch(r"(?:observer|controls|webview)\.cjs:[0-9]{1,5}",
                                str(detail.get("site"))):
                    self.observer_site = detail["site"]
                raise RuntimeError("observer failed")
            require(self.trial.exit_code() is None, "editor exited early")
            if path.exists() and all(p.exists() for p in additional):
                return read(path)
            time.sleep(0.05)
        raise TimeoutError("editor deadline")

    def check(self):
        adoption.selectors(self.profile, self.profile.managed)
        verify(self.root / "extensions/trial", self.files)
        require(digest(self.code) == EDITOR, "editor drift")

    def run(self, step):
        from processes import executable, launch

        self.phase = "preflight"
        windows.require_desktop(hosted=self.hosted)
        self.check()
        if self.profile.managed:
            self.phase = "managed-runtime"
            adoption.engine(self.profile)
        require(not os.path.lexists(self.descriptor), "stale collector")
        self.portfile.unlink(missing_ok=True)
        self.exchange = self.root / f"pass-{step}"
        self.exchange.mkdir()
        self.profile.env["DESKTOP_PASS"] = str(step)
        self.phase = "launch"
        self.deadline = time.monotonic() + 180
        with launch(self.code, arguments(self.root), self.profile) as trial:
            self.trial = trial
            ready = self.wait("ready", self.descriptor, self.portfile)
            self.phase = "ownership"

            def confirm():
                return ownership(trial, self.code, self.profile, ready, read(self.descriptor),
                                 self.portfile, executable)

            ports, endpoint = confirm()
            windows.require_desktop(hosted=self.hosted)
            write(self.exchange / "authorized", {
                "port": ports[0], "endpoint": endpoint, "tokens": self.workload.total,
                "events": COUNT * TASKS + self.workload.round, "increment": INCREMENT,
            })
            self.wait("advance")
            windows.require_desktop(hosted=self.hosted)
            require(confirm() == (ports, endpoint), "changed process ownership")
            self.workload.prepare()
            write(self.exchange / "appended", {})
            ui = self.wait("result")
            require(canonical(ui) == canonical(controls(step)), "incorrect observations")
            require(confirm() == (ports, endpoint), "lost ownership")
            self.phase = "exit"
            write(self.exchange / "done", {})
            # Must exit cleanly before the Job's emergency cleanup, never because of it.
            require(trial.wait(timeout=30) == 0 and trial.retired(), "unclean exit")
            require(not os.path.lexists(self.descriptor), "collector descriptor left behind")
            require(not windows.listeners(ports), "port still listening")
        self.phase = "ledger"
        self.check()
        self.phase = "adoption"
        proof, self.receipt = adoption.audit(self.profile, self.profile.managed, self.receipt)
        self.phase = "ledger"
        return {
            **ui, **proof, **audit(self.profile, self.workload, ui),
            "ports_owned": True, "ports_closed": True,
            "job_retired": True, "descriptor_absent": True,
        }
