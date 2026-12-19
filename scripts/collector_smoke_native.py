"""Transient VS Code owner in a private Rust sandbox, inside run_driver's group/Job."""
from contextlib import closing, contextmanager
import errno
import hashlib
import json
import os
import secrets
import sqlite3
import subprocess
import time

from codex_usage.ledger_queries import query_ledger_records
from codex_usage.ledger_schema import open_ledger
from codex_usage.ledger_writer_contract import LEDGER_SCHEMA_VERSION
from collector_smoke_environment import smoke_environment
from packaged_agent_parallel_smoke import _client
from release.policy import require


def native_environment(root, home):
    require(root.is_absolute() and home.parent == root, "Expected a private synthetic home")
    marker = root / ".codex-usage-sandbox"
    with marker.open("xb") as stream:
        stream.write(b"codex-usage-test-v1\n")
    marker.chmod(0o600)
    env = smoke_environment(root, home)
    env.update(CODEX_USAGE_NATIVE_SANDBOX=str(root), CFFIXED_USER_HOME=str(root),
               PYTHONNOUSERSITE="1", PYTHONDONTWRITEBYTECODE="1")
    return env


def _descriptor(path, process, home, launch):
    deadline = time.monotonic() + 30
    # A Windows open can briefly report EACCES as the atomic publish handle
    # closes. Bound these retries separately within the original startup wait.
    sharing_retries = 20
    while time.monotonic() < deadline:
        require(process.poll() is None, f"Native agent exited before ready: {process.returncode}")
        try:
            raw = path.read_bytes()
        except FileNotFoundError:
            pass
        except PermissionError as error:
            if (os.name != "nt" or error.errno != errno.EACCES
                    or getattr(error, "winerror", None) not in (None, 5, 32, 33)
                    or not sharing_retries):
                raise
            sharing_retries -= 1
        else:
            break
        time.sleep(.025)
    else:
        raise TimeoutError("Native collector descriptor timeout")
    desc = json.loads(raw)
    require(desc.get("pid") == process.pid and desc.get("parent_pid") == os.getpid()
            and desc.get("process_owner") == "transient" and desc.get("launch_id") == launch
            and desc.get("codex_home") == str(home) and desc.get("api_version") == 1
            and type(desc.get("port")) is int and 0 < desc["port"] <= 65535
            and isinstance(desc.get("token"), str) and desc["token"],
            "Native descriptor is not the requested direct VS Code child")
    return desc


def ready(client, desc):
    deadline = time.monotonic() + 90
    while time.monotonic() < deadline:
        status = client._request(desc, "GET", "/v1/status")
        require(status["agent_pid"] == desc["pid"] and status["codex_home"] == desc["codex_home"],
                "Native HTTP status owner mismatch")
        if status["capture_running"] is False:
            require(status["last_capture_outcome"] == "success" and not status["last_capture_error"]
                    and status["last_capture_at"], "Native capture did not succeed")
            coverage = status["coverage"]
            require(coverage["complete"] is True and coverage["stale_sources"] == 0
                    and coverage["pending_files"] == coverage["pending_bytes"] == 0
                    and coverage["history_gap_sources"] == 0
                    and coverage["total_sources"] == coverage["captured_sources"] > 0
                    and coverage["total_bytes"] == coverage["captured_bytes"] > 0,
                    f"Incomplete native capture: stale={coverage['stale_sources']}, "
                    f"pending={coverage['pending_files']}, gaps={coverage['history_gap_sources']}")
            return status
        time.sleep(.05)
    raise TimeoutError("Native capture did not settle")


@contextmanager
def running(command, settings, home, root, environment, *, audit=None):
    require(environment.get("CODEX_USAGE_NATIVE_SANDBOX") == str(root)
            and environment.get("CODEX_HOME") == str(home)
            and environment.get("CODEX_USAGE_NATIVE_PROFILE") is None,
            "Native collector requires the synthetic sandbox")
    descriptor = home / ".codex-usage/agent.json"
    require(not descriptor.exists(), "Unexpected existing native descriptor")
    client = _client()
    launch = secrets.token_hex(24)
    args = [*command, "--parent-pid", str(os.getpid()), "--launch-id", launch,
            "--settings-file", str(settings)]
    if audit is not None:
        args.extend(["--capture-audit", str(audit)])
    # Do not detach this process. The driver must own it on timeout as well
    # as on success, including when its descriptor never becomes available.
    with subprocess.Popen(args, env=environment, cwd=root, stdin=subprocess.DEVNULL,
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as process:
        try:
            desc = _descriptor(descriptor, process, home, launch)
            ready(client, desc)
            yield client, desc
            require(process.poll() is None, "Native collector exited before shutdown")
            reply = client._request(desc, "POST", "/v1/shutdown", {})
            require(reply.get("stopping") is True and process.wait(timeout=10) == 0
                    and not descriptor.exists(), "Unclean native collector shutdown")
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=10)


def verify_lock(command, settings, home, root, environment, client, desc, revision):
    other = subprocess.run([*command, "--capture-once", "--settings-file", str(settings)],
                           env=environment, cwd=root, stdin=subprocess.DEVNULL,
                           capture_output=True, timeout=15)
    require(other.returncode == 2 and b"agent is already running for " in other.stderr,
            "Second writer was not rejected by the collector lock")
    require(json.loads((home / ".codex-usage/agent.json").read_bytes()) == desc
            and ready(client, desc)["ledger_revision"] == revision,
            "Second writer disturbed the collector owner or ledger")


def verify_migration(path, baseline, capture, unchanged):
    receipts = list(path.parent.glob("*.schema-5-backup-*/snapshot.json"))
    require(len(receipts) == 1, "Missing or ambiguous schema-5 migration backup")
    receipt = json.loads(receipts[0].read_bytes())
    snapshot = receipts[0].with_name("ledger.sqlite3")
    with snapshot.open("rb") as stream:
        require(receipt["schema_version"] == 5 and receipt["usage_events"] == baseline[0]
                and receipt["size_bytes"] == snapshot.stat().st_size
                and receipt["sha256"] == hashlib.file_digest(stream, "sha256").hexdigest(),
                "Schema-5 backup digest or receipt mismatch")
    schema = "select value from ledger_meta where key='schema_version'"
    totals = "select count(*),sum(total_tokens),sum(output_tokens) from ledger_usage_events"
    with closing(sqlite3.connect(snapshot.as_uri() + "?mode=ro&immutable=1", uri=True)) as db:
        require(db.execute(schema).fetchone() == ("5",)
                and db.execute(totals).fetchone() == baseline == (21, 14120, 12020)
                and db.execute("pragma integrity_check").fetchone() == ("ok",),
                "Schema-5 backup is not a restorable copy of the fixture")
        db.row_factory = sqlite3.Row
        before = query_ledger_records(db)
        original = {tuple(r) for r in db.execute("select * from ledger_usage_events")}
    for reply in (capture, unchanged):
        require(reply["status"]["coverage"]["complete"] is True
                and reply["stats"]["file_errors"] == reply["stats"]["pending_files"] == 0,
                "Incomplete native coverage after schema-5 migration")
    with open_ledger(path, read_only=True) as db:
        version = int(db.execute(schema).fetchone()[0])
        facts = db.execute("select count(*) from ledger_speed_facts where reason=''").fetchone()[0]
        retained = {tuple(r) for r in db.execute("select * from ledger_usage_events")}
        superseded = {r[0] for r in db.execute(
            "select generation_id from ledger_generations where status='superseded'")}
        require(superseded <= {event[1] for event in original} and original <= retained
                and len(retained) == len(original) + sum(event[1] in superseded for event in original)
                and not db.execute("select 1 from ledger_generations where status='staging'").fetchone()
                and not db.execute("pragma foreign_key_check").fetchone(),
                "Native migration lost original events or retained unexpected generations")
        require(version == LEDGER_SCHEMA_VERSION and facts == 20
                and len(before) == baseline[0] and query_ledger_records(db) == before,
                "Native migration changed accounting or failed speed recovery")
    return {"schema_before": receipt["schema_version"], "schema_after": version,
            "backup_verified": True, "coverage_complete": True, "usage_equal": True,
            "speed_facts": facts}
