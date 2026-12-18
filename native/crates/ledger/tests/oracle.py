"""Test-only differential oracle. Run with -B; emits frozen JSON on stdout."""
from pathlib import Path
import hashlib
import os
import subprocess
import json
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[4]
previous = sys.argv[1:2] == ["previous"]
if previous:
    if staged := os.getenv("USAGE_LEDGER_TEST_PREVIOUS_ZIP"):
        # A disposable host may have only the pinned archive, not a checkout.
        archive = Path(staged)
        expected = "958468a5dc89480f119cedeec8373276a30d80c3e9e0f2d1e1e47a5740f06d02"
        if (
            archive != ROOT / "previous.zip"
            or archive.is_symlink()
            or hashlib.sha256(archive.read_bytes()).hexdigest() != expected
        ):
            raise ValueError("expected the reviewed v2.13.10 source archive")
    else:
        archive = Path(sys.argv[2]).parent / "previous.zip"
        with archive.open("xb") as handle:
            subprocess.run(["git", "archive", "--format=zip", "v2.13.10", "src/codex_usage"],
                           cwd=ROOT, stdout=handle, check=True)
    sys.path.insert(0, str(archive / "src"))
else:
    sys.path.insert(0, str(ROOT / "src"))
from codex_usage import allowance_window_tracking as windows  # noqa: E402 - import only from the selected reference tree
from codex_usage import dashboard_preparation_tracking as dashboard  # noqa: E402 - import only from the selected reference tree
from codex_usage.ledger_schema import open_ledger, increment_ledger_revision  # noqa: E402 - import only from the selected reference tree


def schema(db):
    return [list(row) for row in db.execute("""
        select type,name,tbl_name,sql from sqlite_schema where sql is not null
        order by rowid""")]


def freeze(path):
    from codex_usage import allowance_usage_continuity as continuity
    from codex_usage.checkpoint_history_contract import history_contract_sql
    with open_ledger(path) as db:
        fresh = schema(db)
        print('{')
        for table in ("schema_meta", "ledger_meta"):
            print(f'  "{table}":', json.dumps(list(map(list, db.execute(
                f"select key,value from {table} order by rowid")))) + ',')
        db.execute("begin immediate")
        windows.ensure_tracking(db)
        contract = db.execute("select contract from allowance_window_tracking").fetchone()[0]
        tracked = schema(db)
        continuity._ensure(db)
        complete = schema(db)
        print('  "window_contract":', json.dumps(contract) + ',')
        print('  "history_contract":', json.dumps(history_contract_sql()) + ',')
        for key, group in [
            ("base", [r for r in fresh if r[1] not in
                      (dashboard.TABLE, dashboard.journal.TABLE, "quota_live_source_idx")
                      and r[0] != "trigger"]),
            ("guards", [r for r in fresh if r[1].startswith("codex_writer_")]),
            ("dashboard", [r for r in fresh if r[1] in (dashboard.TABLE, dashboard.journal.TABLE)
                           or r[1] in dashboard.definitions()]),
            ("live", [r for r in fresh if r[1] == "quota_live_source_idx"]),
            ("windows", tracked[len(fresh):]),
            ("continuity", complete[len(tracked):]),
        ]:
            print(f'  "{key}": [')
            print(",\n".join("    " + json.dumps(r) for r in group))
            print("  ]" + ("," if key != "continuity" else ""))
        print('}')
        db.rollback()


def inspect(path, tracked):
    from codex_usage import allowance_usage_continuity as continuity
    with open_ledger(path) as db:
        if tracked:
            db.execute("begin immediate")
            windows.ensure_tracking(db)
            continuity._ensure(db)
            db.commit()
        ddl = list(map(list, db.execute(
            "select type,name,tbl_name,sql from sqlite_schema order by rowid")))
        rows = {}
        for kind, name, *_ in ddl:
            if kind == "table":
                rows[name] = list(map(list, db.execute(f'select * from "{name}" order by rowid')))
                if name in (dashboard.TABLE, continuity.TABLE):
                    epoch = rows[name][0][0]
                    assert len(epoch) == 32 and int(epoch, 16) >= 0
                    rows[name][0][0] = "<epoch>"
        print(json.dumps([ddl, rows, db.execute("pragma recursive_triggers").fetchone()[0]]))


def write(path):
    import sqlite3
    from codex_usage.ledger_writer_contract import validate_writer_contract
    with open_ledger(path) as db:
        validate_writer_contract(db)
        windows.ensure_tracking(db)
        assert windows.tracking_valid(db) and dashboard.token(db)
        db.execute("insert into ledger_models(model_key) values ('python')")
        db.execute("""insert into quota_observations values
            ('p','2026-10-01T00:00:00Z','2026-10-01T00:00:00Z',1,
            'demo','primary','plus',42.0,300,null,null,null)""")
        value = increment_ledger_revision(db)
        db.commit()
        print(json.dumps([sqlite3.sqlite_version, value, dashboard.token(db)]))


def contend(path):
    import sqlite3
    from filelock import Timeout
    from codex_usage.cache_refresh_lock import acquire_cache_refresh_lock
    blocked = []
    try:
        with acquire_cache_refresh_lock(path, timeout=0):
            pass
    except Timeout:
        blocked.append("refresh")
    with sqlite3.connect(path, timeout=0) as db:
        try:
            db.execute("begin immediate")
        except sqlite3.OperationalError as error:
            if error.sqlite_errorcode != sqlite3.SQLITE_BUSY:
                raise
            blocked.append("writer")
    print(json.dumps(blocked))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        mode = sys.argv[1] if len(sys.argv)>1 else "freeze"
        if mode == "freeze":
            sys.stdout.reconfigure(newline="\n")
            freeze(Path(tmp) / "oracle.db")
        elif mode in ("fresh", "tracked"):
            inspect(Path(tmp) / "oracle.db", mode == "tracked")
        elif mode in ("previous", "current"):
            write(Path(sys.argv[2]))
        elif mode == "contend":
            contend(Path(sys.argv[2]))
        elif mode == "verify":
            from codex_usage.ledger_repair_snapshot import verify_repair_snapshot
            print(json.dumps(verify_repair_snapshot(Path(sys.argv[2]))))
        else:
            raise ValueError(mode)
