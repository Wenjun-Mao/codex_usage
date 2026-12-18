"""Local negative controls. No launch, download, live listener or user data."""

from contextlib import closing, contextmanager
import copy
import io
import json
import os
from pathlib import Path, PureWindowsPath
import socket
import sqlite3
import struct
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import run
import artifacts
import evidence
import session
import windows


def receipt():
    record = {
        "schema": evidence.SCHEMA, "target": "win32-x64", "mode": "hosted",
        "source_sha": "a" * 40, "version": "3.0.0", "host": evidence.HOST.copy(),
        "package_sha256": "b" * 64, "agent_sha256": "c" * 64,
        "passed": True, "temporary_tree_removed": True, "passes": [],
    }
    for step in (1, 2):
        record["passes"].append({
            **evidence.expected_ui(step), "requests": ["startup", "manual"],
            "revisions": [step * 3, step * 3 + 2], "parsed_files": [4 if step == 1 else 0, 1],
            "trusted_tokens": 291_000 if step == 1 else 326_000,
            "ports_owned": True, "ports_closed": True, "job_retired": True,
            "descriptor_absent": True, "wal_bytes": 0,
        })
    return record


class Admission(unittest.TestCase):
    def test_hosted_short_name_checks_ancestors_before_expansion(self):
        short = PureWindowsPath("C:/Users/RUNNER~1/Temp")
        full = PureWindowsPath("C:/Users/runneradmin/Temp")
        with (patch.object(artifacts, "ordinary") as inspect,
              patch.object(PureWindowsPath, "resolve", return_value=full, create=True) as resolve,
              patch.object(PureWindowsPath, "samefile", return_value=True, create=True) as same):
            self.assertEqual(run.hosted_scratch(short), full)
            self.assertEqual([c.args[0] for c in inspect.call_args_list], [*reversed(short.parents), short])
            same.return_value = False
            with self.assertRaisesRegex(ValueError, "changed"):
                run.hosted_scratch(short)
            resolve.reset_mock()
            inspect.side_effect = [None, ValueError("reparse point")]
            with self.assertRaisesRegex(ValueError, "reparse"):
                run.hosted_scratch(short)
            resolve.assert_not_called()

    def test_pins_and_exact_evidence(self):
        record = receipt()
        pins = {k: record[k] for k in ("source_sha", "package_sha256", "version", "agent_sha256")}
        evidence.validate_hosted(record, **pins)
        for key in record:
            with self.subTest(key=key), self.assertRaises(ValueError):
                evidence.validate_hosted({**record, key: None}, **pins)
        for key in pins:
            other = "3.0.1" if key == "version" else "0" * len(pins[key])
            with self.subTest(key=key), self.assertRaises(ValueError):
                evidence.validate_hosted(record, **{**pins, key: other})
        for key, value in (
            ("revisions", [4, 5]), ("revisions", [6, 6]), ("revisions", [6, True]),
            ("revisions", [0, 8]), ("ports_closed", 1), ("job_retired", False),
            ("wal_bytes", False), ("extra", "unexpected"), ("parsed_files", [4, 1]),
            ("visible_tokens", [256000, 291000]), ("opened", "command"),
        ):
            other = copy.deepcopy(record)
            other["passes"][1][key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                evidence.validate_hosted(other, **pins)

    def test_local_mode_requires_pins_and_hosted_rejects_overrides(self):
        args = ["run.py", "--vsix", "unused", "--output", "unused"]
        for extra in (["--interactive"], ["--hosted", "--host-zip", "other"], ["--hosted", "--release"]):
            with patch.object(sys, "argv", args + extra), patch("sys.stderr", io.StringIO()):
                with self.assertRaises(SystemExit):
                    run.parse()

    def test_no_interactive_desktop_is_terminal(self):
        with patch.object(windows, "require_desktop", side_effect=ValueError), patch.object(
            run, "inputs"
        ) as inputs, self.assertRaises(ValueError):
            run.run(SimpleNamespace(hosted=False), {})
        inputs.assert_not_called()

    def test_session_zero_never_admits_manual_or_self_hosted_modes(self):
        env = {"PROCESSOR_ARCHITECTURE": "AMD64", "GITHUB_ACTIONS": "true",
               "RUNNER_OS": "Windows", "RUNNER_ARCH": "X64", "RUNNER_ENVIRONMENT": "self-hosted"}
        with (
            patch.object(sys, "platform", "win32"),
            patch.dict(os.environ, env),
            patch.object(windows.c, "WinDLL", create=True) as library,
        ):
            # The unfilled session DWORD is zero. Only the runner's own
            # noninteractive desktop is eligible; no input-desktop query.
            library.return_value.GetThreadDesktop.return_value = 123
            with self.assertRaisesRegex(ValueError, "session zero"):
                windows.require_desktop(hosted=False)
            with self.assertRaisesRegex(ValueError, "expected hosted"):
                windows.require_desktop(hosted=True)
            os.environ["RUNNER_ENVIRONMENT"] = "github-hosted"
            windows.require_desktop(hosted=True)
            library.return_value.GetUserObjectInformationW.assert_not_called()

    def test_no_unsafe_unpacking(self):
        for name in ("/absolute", "a/../b", "a\\b", "a:b", "con.txt", "dir/nul",
                     "dir/aux.png", "trailing.", "trailing ", "x//y", "file/./one", "FIRST"):
            with self.subTest(name=name), ZipFile(io.BytesIO(), "w") as archive:
                archive.writestr("first", b"x")
                archive.writestr(name, b"y")
                with self.assertRaises(ValueError):
                    artifacts.inventory(archive, 1024)


class Listeners(unittest.TestCase):
    def test_listener_layout_and_filter(self):
        address = socket.inet_aton("127.0.0.1")
        row = struct.pack("<I4sIIII", 2, address, socket.htons(9001), 0, 0, 8)
        data = struct.pack("<I", 1) + row
        self.assertEqual(list(windows.matching(data, False, [9001], ())), [(8, address, 9001)])
        self.assertEqual(list(windows.matching(data, False, [9002], ())), [])
        ipv6 = bytes(15) + b"\x01"
        data = struct.pack("<I16sII16sIIII", 1, ipv6, 0, socket.htons(9100), bytes(16), 0, 0, 2, 7)
        self.assertEqual(list(windows.matching(data, True, (), [7])), [(7, ipv6, 9100)])
        with self.assertRaises(ValueError):
            list(windows.matching(data[:-1], True, (), ()))

    def test_wrong_pid_or_non_loopback(self):
        loopback = socket.inet_aton("127.0.0.1")
        for row in ((9, loopback, 4567), (8, bytes(4), 4567), (8, loopback, 4569)):
            with patch.object(windows, "listeners", return_value=[row, (7, loopback, 4568)]):
                with self.assertRaises(ValueError):
                    windows.confirm((4567, 4568), (8, 7))


class Synthetic(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.stage = Path(self.temp.name).resolve()
        self.root = self.stage / "test"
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

    def test_release_notices_required(self):
        path, pin, release = self.package(notices=False)
        with self.assertRaisesRegex(ValueError, "missing release notices"):
            artifacts.extension(path, self.root / "trial", pin=pin, release=release)

    def test_private_rehearsal_is_not_a_release(self):
        path, pin, _ = self.package(private=True)
        target = self.root / "trial"
        with self.assertRaises(ValueError):
            artifacts.extension(path, target, pin=pin, release={"publisher": "other"})
        self.assertFalse(target.exists())
        with self.assertRaises(ValueError):
            artifacts.extension(path, target, pin="0" * 64, release=None)
        self.assertFalse(target.exists())
        identifier, version, files = artifacts.extension(path, target, pin=pin, release=None)
        self.assertEqual((identifier, version), (artifacts.PRIVATE_ID, "0.0.0"))
        (target / artifacts.AGENT).write_bytes(b"changed")
        with self.assertRaises(ValueError):
            artifacts.verify(target, files)

    def test_settings_and_editor_environment(self):
        with patch.dict(os.environ, {"SHOULD_NOT_PASS": "fixture", "CODEX_HOME": "not-synthetic"}):
            profile = session.setup(self.root, "synthetic.example", "3.0.0", "os-only")
        args = session.arguments(self.root)
        for name in ("SHOULD_NOT_PASS", "VSCODE_IPC_HOOK_CLI", "CODEX_USAGE_NATIVE_PROFILE"):
            self.assertNotIn(name, profile.env)
        for name, value in profile.env.items():
            if name not in ("SystemRoot", "WINDIR", "DESKTOP_ID", "DESKTOP_VERSION",
                            "TZ", "PYTHONNOUSERSITE", "PYTHONDONTWRITEBYTECODE"):
                self.assertTrue(Path(value).is_relative_to(self.stage), name)
        self.assertFalse(Path(profile.env["CODEX_CLI_PATH"]).exists())
        self.assertIn("--remote-debugging-port=0", args)
        self.assertIn("--remote-debugging-address=127.0.0.1", args)
        self.assertFalse(any(arg.startswith(("--headless", "--install", "--no-sandbox")) for arg in args))
        self.assertEqual(session.read(self.root / "data/user-data/User/settings.json")["codexUsage.range"], "all")
        settings = session.read(self.root / "settings/settings.json")
        self.assertEqual(Path(settings["codex_home"]), profile.home)
        self.assertIsNone(settings["capture_interval_minutes"])

    def test_capture_oracle(self):
        with closing(sqlite3.connect(":memory:")) as db:
            db.execute("create table capture_runs(run_id integer primary key,request_kind,"
                       "ledger_revision,files_parsed,stats_json)")
            stats = json.dumps(dict(files_appended=1, files_reused=3, file_errors=0))
            for i, parsed in enumerate([4, 1, 0, 1]):
                db.execute("insert into capture_runs values (?,?,?,?,?)", (
                    i, "manual" if i % 2 else "startup", i + 1, parsed, stats,
                ))
            self.assertEqual(session.contract(db, 2)["parsed_files"], [0, 1])
            for field in ("request_kind='startup'", "ledger_revision=3", "files_parsed=0",
                          "stats_json=replace(stats_json,'3','2')"):
                with self.subTest(field=field):
                    db.execute("savepoint original")
                    db.execute(f"update capture_runs set {field} where run_id=3")
                    with self.assertRaises(ValueError):
                        session.contract(db, 2)
                    db.execute("rollback to original")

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
                self.assertTrue((test.exchange / "done").exists())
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
            for step in (1, 2):
                result = test.run(step)
                self.assertTrue(result["job_retired"] and result["descriptor_absent"])
                self.assertEqual(result["visible_tokens"][-1], test.workload.total)
                self.assertTrue((test.exchange / "appended").exists())

    def test_job_restart(self):
        self.drive()

    def test_retained_port(self):
        with self.assertRaisesRegex(ValueError, "port still listening"):
            self.drive("port")

    def test_retained_job(self):
        with self.assertRaisesRegex(ValueError, "unclean exit"):
            self.drive("job")

    def test_retained_descriptor(self):
        with self.assertRaisesRegex(ValueError, "descriptor left behind"):
            self.drive("descriptor")

    def test_foreign_host(self):
        with self.assertRaisesRegex(ValueError, "foreign collector or host"):
            self.drive("host")
        self.assertFalse((self.root / "pass-1/authorized").exists())


class Managed(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.path = self.root / "usage-ledger.sqlite3"
        self.external = self.root / "usage-ledger.sqlite3.native-v3.json"
        self.db = sqlite3.connect(self.path)
        self.addCleanup(self.db.close)
        self.db.execute("create table ledger_meta(key text,value text)")
        identity = patch.object(windows, "file_identity", return_value="3:2:1")
        self.identity = identity.start()
        self.addCleanup(identity.stop)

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

    def check(self, previous=None):
        return session.adoption.check(self.db, self.path, True, previous)

    def test_both_modes(self):
        for managed in (True, False):
            root = self.root / str(managed)
            root.mkdir()
            name = "synthetic.codex-usage-dashboard" if managed else artifacts.PRIVATE_ID
            p = session.setup(root, name, "3.0.0" if managed else "0.0.0", "system")
            session.adoption.selectors(p, managed)
            self.assertEqual(managed, p.managed)
            self.assertEqual("CODEX_USAGE_NATIVE_SANDBOX" in p.env, not managed)
            self.assertEqual((root / ".codex-usage-sandbox").exists(), not managed)
            with self.assertRaises(ValueError):
                session.adoption.selectors(p, not managed)

    def test_receipt_and_guards(self):
        session.adoption.check(self.db, self.path, False, None)
        self.adopt()
        with self.assertRaises(ValueError):
            session.adoption.check(self.db, self.path, False, None)
        proof, previous = self.check()
        self.assertEqual(evidence.expected_ui(1), {**evidence.controls(1), **proof})
        proof, _ = self.check(previous)
        self.assertEqual(evidence.expected_ui(2), {**evidence.controls(2), **proof})
        with self.assertRaises(ValueError):
            self.check(b"different")
        self.identity.return_value = "4:2:1"
        with self.assertRaises(ValueError):
            self.check()

    def test_pending(self):
        self.adopt("native_v3_pending")
        with self.assertRaises(ValueError):
            self.check()

    def test_wrong_initial_revision(self):
        self.adopt(initial=1)
        with self.assertRaises(ValueError):
            self.check()

    def test_legacy_writer_and_tampered_sidecar(self):
        self.adopt()
        with self.assertRaisesRegex(sqlite3.OperationalError, "codex_usage_native_v3"):
            self.db.execute("update ledger_meta set key='native_v3_pending'")
        self.external.write_bytes(b"{}")
        with self.assertRaises(ValueError):
            self.check()

    def test_same_guard_count_wrong_definition(self):
        self.adopt()
        self.db.execute("drop trigger usage_native_v3_capture_runs_update")
        with self.assertRaises(ValueError):
            self.check()
        self.db.execute("create trigger usage_native_v3_capture_runs_update before update "
                        "on capture_runs begin select 1; end")
        with self.assertRaises(ValueError):
            self.check()
