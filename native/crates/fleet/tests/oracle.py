"""Optional, test-only differential check. No worker, renderer, or home discovery."""
import ast
import contextlib
import json
from pathlib import Path
import sqlite3
import sys

ROOT = Path(__file__).resolve().parents[4]
SOURCE = ROOT / "output/performance-3.0/web/release-214-repair"
sys.path.insert(0, str(SOURCE))
import fleet_export  # noqa: E402 - import only from the selected reference tree


def helpers():
    # Keep the original data-plane functions, without importing the worker
    # or the application (the system oracle only needs the standard library).
    path = SOURCE / "fleet_ledger.py"
    module = ast.parse(path.read_text(encoding="utf-8"))
    module.body = [node for node in module.body if not (
        isinstance(node, ast.ImportFrom) and
        (node.module.startswith("codex_usage") or node.module == "review_worker")
    ) and not isinstance(node, ast.If)]
    namespace = {}
    exec(compile(module, str(path), "exec"), namespace)
    return namespace


def database(name):
    return stage / name / ".codex-usage/usage-ledger.sqlite3"


def read(name):
    return contextlib.closing(sqlite3.connect(database(name).as_uri() + "?mode=ro", uri=True))


stage = Path(sys.argv[1])
api = helpers()
exports = []
for host in ("remote-a", "remote-b"):
    name = "input-" + host
    payload = fleet_export.export(database(name))
    received = api["read_export"](stage / (host + ".json"))
    assert json.loads(json.dumps(payload)) == received
    with read(name) as original:
        expected_ids = fleet_export.identities(original)
        assert expected_ids == json.loads((stage / (host + ".ids")).read_text())
    exports.append((host, received))

for mode in ("remote-a", "remote-b", "all"):
    inputs = [pair for pair in exports if mode == "all" or mode == pair[0]]
    with contextlib.closing(sqlite3.connect(":memory:")) as reference, read(mode) as actual:
        states = []
        if mode == "all":
            with read("local") as local:
                local.backup(reference)
            states.append(json.loads(reference.execute(
                "select value from ledger_meta where key='image_backfill_state_v1'").fetchone()[0]))
        else:
            schema = ROOT / "native/crates/ledger/src/schema7.json"
            for kind, name, table, sql in json.loads(schema.read_text())["base"]:
                reference.execute(sql)
        reference.create_function("codex_usage_writer_epoch", 0, lambda: 1)
        reference.execute("pragma foreign_keys=on")
        api["require_disjoint"]([fleet_export.identities(reference)] +
                                [api["remote_identities"](data) for _, data in inputs])
        shared = {fleet_export.project_key(key): key for key, in reference.execute(
            "select project_key from ledger_projects where repository_url!=''")}
        counts = api["totals"](reference)
        for host, data in inputs:
            counts.update(api["expected"](data))
            api["import_usage"](reference, data, host, shared)
            states.append(data["image"])
        assert counts == api["totals"](actual) == api["totals"](reference)
        for table, _ in api["TABLES"].values():
            sql = "select * from " + table + " order by rowid"
            assert list(reference.execute(sql)) == list(actual.execute(sql)), table
        assert api["merge_image_state"](states) == json.loads(actual.execute(
            "select value from ledger_meta where key='image_backfill_state_v1'").fetchone()[0])
print("verified")
