"""Temp-only doubles at the operating-system boundary of the Windows release tools."""
from contextlib import closing, contextmanager, redirect_stderr
import io
import json
import os
from pathlib import Path, PureWindowsPath
import sqlite3
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest.mock import patch
from zipfile import ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "windows/desktop"))
import run  # noqa: E402
import artifacts  # noqa: E402
import evidence  # noqa: E402
import session  # noqa: E402
import windows  # noqa: E402


class Stage:
    def __init__(self, directory):
        self.stage = Path(directory).resolve()
        self.root = self.stage / "trial"
        self.root.mkdir()

    def package(self, *, private=False, notices=True):
        path = self.stage / "trial.vsix"
        publisher, name = (artifacts.PRIVATE_ID.split(".") if private
                           else ("synthetic", "codex-usage-dashboard"))
        version = "0.0.0" if private else "3.0.0"
        manifest = dict(publisher=publisher, name=name, version=version, private=private,
                        main="./out/extension.js", activationEvents=["onStartupFinished"])
        with ZipFile(path, "w") as archive:
            archive.writestr("extension.vsixmanifest",
                '<Root xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011">'
                f'<Identity Id="{name}" Publisher="{publisher}" Version="{version}" '
                'TargetPlatform="win32-x64"/></Root>')
            archive.writestr("extension/package.json", json.dumps(manifest))
            if notices and not private:
                archive.writestr("extension/THIRD_PARTY_NOTICES.txt", "synthetic notices")
            archive.writestr("extension/out/extension.js", "not executable")
            archive.writestr("extension/" + artifacts.AGENT, "not executable")
        return path, artifacts.digest(path), manifest

    def drive(self, fault=""):
        package, pin, release = self.package()
        (self.root / "extensions").mkdir()
        name, version, files = artifacts.extension(
            package, self.root / "extensions/trial", pin=pin, release=release,
        )
        profile = session.setup(self.root, name, version, "system")
        code = self.stage / "Code.exe"
        code.write_bytes(b"inert")
        test = session.Journey(profile, code, files)
        test.descriptor.parent.mkdir()

        @contextmanager
        def launch(_code, _args, _profile):
            step = int(profile.env["DESKTOP_PASS"])
            session.write(test.descriptor, {
                "pid": 3, "parent_pid": 2, "api_version": 1, "process_owner": "transient",
                "codex_home": str(profile.home), "port": 9002,
            })
            test.portfile.write_text("9001\n/devtools/browser/" + "a"*36, encoding="ascii")
            session.write(test.exchange / "ready", {"host": 2})
            session.write(test.exchange / "advance", {})
            session.write(test.exchange / "result", evidence.controls(step))

            def wait(timeout):
                if not (test.exchange / 'done').exists():
                    raise RuntimeError('missing control receipt')
                if fault != "descriptor":
                    test.descriptor.unlink()
                return 0

            yield SimpleNamespace(job=object(), pid=1, wait=wait, exit_code=lambda: None,
                                  retired=lambda: fault != "job")

        def executable(job, pid):
            return code if pid == 1 or (pid == 2 and fault != "host") else profile.native

        module = SimpleNamespace(launch=launch, executable=executable)
        with (
            patch.dict(sys.modules, processes=module),
            patch.object(windows, "require_desktop"),
            patch.object(windows, "confirm"),
            patch.object(windows, "listeners", return_value=[True] if fault == "port" else []),
            patch.object(session.adoption, "engine"),
            patch.object(session.adoption, "audit", return_value=({}, None)),
            patch.object(session, "EDITOR", artifacts.digest(code)),
            patch.object(session, "audit", return_value={}),
        ):
            passes = []
            for step in (1, 2):
                result = test.run(step)
                passes.append(dict(retired=result["job_retired"], gone=result["descriptor_absent"],
                    visible=result["visible_tokens"][-1], appended=(test.exchange / "appended").exists()))
            return passes

    def ledger(self, params):
        self.path = self.root / "usage-ledger.sqlite3"
        self.external = self.root / "usage-ledger.sqlite3.native-v3.json"
        with closing(sqlite3.connect(self.path)) as self.db, patch.object(
                windows, "file_identity", return_value=params.get("identity", "3:2:1")):
            self.db.execute("create table ledger_meta(key text,value text)")
            self.adopt(**params.get("receipt", {}))
            if params.get("replace"):
                self.db.execute("drop trigger usage_native_v3_capture_runs_update")
                self.db.execute("create trigger usage_native_v3_capture_runs_update before update "
                                "on capture_runs begin select 1; end")
            if params.get("changed"):
                self.external.write_bytes(b"{}")
            if params.get("mutate"):
                self.db.execute("update ledger_meta set key='native_v3_pending'")
            proof, _ = session.adoption.check(self.db, self.path, params.get("managed", True),
                                             params.get("previous"))
            return proof

    def adopt(self, key="native_v3_adopted", initial=0):
        raw = json.dumps({
            "version": 1, "adoption": "00000000-0000-4000-8000-000000000001",
            "identity": "3:2:1", "initial_revision": initial, "origin": "Fresh",
        }, separators=(",", ":"))
        self.db.execute("insert into ledger_meta values(?,?)", (key, raw))
        self.external.write_bytes(raw.encode())
        schema = artifacts.HERE.parents[2] / "crates/ledger/src/schema7.json"
        for _, old, table, _ in json.loads(schema.read_bytes())["guards"]:
            if table in {"allowance_event_costs", "allowance_report_cache", "rendered_reports",
                         "speed_html_cache", "speed_report_cache"}:
                continue
            op = old.split("_")[-1]
            self.db.execute(f'create table if not exists "{table}"(unused)')
            self.db.execute(
                f'CREATE TRIGGER "usage_native_v3_{table}_{op}" BEFORE {op} ON "{table}" '
                "WHEN codex_usage_native_v3() IS NOT 1 BEGIN SELECT RAISE(ABORT, "
                "'native Codex Usage collector required'); END"
            )
        self.db.commit()


    def profile(self, params):
        with patch.dict(os.environ, {"SHOULD_NOT_PASS": "fixture", "CODEX_HOME": "not-synthetic"}):
            profile = session.setup(self.root, params["id"], params["version"], "system")
        session.adoption.selectors(profile, params["managed"])
        relative = {k: str(Path(v).relative_to(self.stage)).replace("\\", "/")
                    if Path(v).is_relative_to(self.stage) else "external" for k, v in profile.env.items()}
        settings = session.read(self.root / "settings/settings.json")
        return dict(env=relative, managed=profile.managed, args=session.arguments(self.root),
                    marker=(self.root / ".codex-usage-sandbox").exists(),
                    cli=Path(profile.env["CODEX_CLI_PATH"]).exists(),
                    home=Path(settings["codex_home"]) == profile.home, interval=settings["capture_interval_minutes"],
                    editor=session.read(self.root / "data/user-data/User/settings.json"))

    def inspect(self, params):
        private = params.get("private", False)
        path, pin, manifest = self.package(private=private, notices=params.get("notices", True))
        target = self.root / "trial"
        identifier, version, files = artifacts.extension(path, target, pin=params.get("pin", pin),
            release=manifest if params.get("release", not private) else None)
        if params.get("tamper"):
            (target / artifacts.AGENT).write_bytes(b"modified")
        artifacts.verify(target, files)
        return [identifier, version]


def desktop(params):
    op = params["op"]
    if op == "captures":
        with closing(sqlite3.connect(":memory:")) as db:
            db.execute("create table capture_runs(run_id integer primary key,request_kind,"
                       "ledger_revision,files_parsed,stats_json)")
            db.executemany("insert into capture_runs values (?,?,?,?,?)", [
                (*fields, json.dumps(stats)) for *fields, stats in params["runs"]])
            return session.contract(db, params["step"])
    if op == "inventory":
        with ZipFile(io.BytesIO(), "w") as archive:
            for name in params["entries"]:
                archive.writestr(name, b"placeholder")
            artifacts.inventory(archive, 1024)
        return True
    if op == "match":
        return [[pid, address.hex(), number] for pid, address, number in windows.matching(
            bytes.fromhex(params["raw"]), params["ipv6"], params["ports"], params["owners"])]
    if op == "confirm":
        with patch.object(windows, "listeners", return_value=[
                (pid, bytes.fromhex(ip), port) for pid, ip, port in params["rows"]]):
            windows.confirm(params["ports"], params["owners"])
        return True
    if op == "mode":
        with patch.object(sys, "platform", "win32"), patch.dict(os.environ, params["env"]), patch.object(
                windows.c, "WinDLL", create=True) as library:
            library.return_value.GetThreadDesktop.return_value = 123
            windows.require_desktop(hosted=params["hosted"])
            return library.return_value.GetUserObjectInformationW.call_count
    if op == "options":
        with patch.object(sys, "argv", ["run.py", "--vsix", "unused", "--output", "unused", *params["args"]]), redirect_stderr(io.StringIO()):
            try:
                return run.parse().hosted
            except SystemExit as exc:
                return {"exit": exc.code}
    if op == "scratch":
        with (patch.object(artifacts, "ordinary") as visited,
              patch.object(PureWindowsPath, "resolve", return_value=PureWindowsPath(params["expanded"]), create=True),
              patch.object(PureWindowsPath, "samefile", return_value=params["same"], create=True)):
            dest = run.hosted_scratch(PureWindowsPath(params["short"]))
            return {"expanded": dest.as_posix(), "checked": [v.args[0].as_posix() for v in visited.call_args_list]}
    with TemporaryDirectory() as directory:
        stage = Stage(directory)
        if op == "journey":
            return stage.drive(params.get("fault", ""))
        return {"ledger": stage.ledger, "profile": stage.profile, "package": stage.inspect}[op](params)
