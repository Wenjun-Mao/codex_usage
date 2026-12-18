"""Pure offline verifier. Importable by the producer and qualification consumers."""

import json
import re

VERSION = "1.141.0"
COMMIT = "2a59476c9bfcb90b3ddc372c36762471b7dfad1c"
HOST = {
    "version": VERSION,
    "commit": COMMIT,
    "url": f"https://vscode.download.prss.microsoft.com/dbazure/download/stable/{COMMIT}/VSCode-win32-x64-{VERSION}.zip",
    "sha256": "30ef5f55c377452af33009d0a8ac29a15cf8f770782bff42fe987c30da272223",
}
SCHEMA = "codex-usage-windows-desktop/v1"
TARGET = "win32-x64"
# Sorted [name, tbl_name, sql] from the frozen native-v3 writer contract.
GUARD_SHA256 = "2a99e45f99a54abd12f2a2874616adf882fb75e5ebd449dbbc65c4b6ddfc4a2d"


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def canonical(record):
    return (json.dumps(record, sort_keys=True, separators=(",", ":"), allow_nan=False) + "\n").encode()


def controls(step):
    # Independent of the workload generator and of the returned editor text.
    before, after = ((256_000, 291_000), (291_000, 326_000))[step - 1]
    return {
        "activated": True,
        "opened": "status-bar",
        "captured": "webview",
        "visible_tokens": [before, after],
        "visible_events": [255 + step, 256 + step],
        "vscode": VERSION,
    }


def expected_ui(step):
    """Expected hosted interaction and the backing writer witnessed after exit."""
    return {
        **controls(step),
        "managed_rollout": True,
        "native_v3_adopted": True,
        "native_v3_guards": 108,
        "native_v3_guard_sha256": GUARD_SHA256,
        "adoption": "fresh" if step == 1 else "reopened",
    }


def validate_hosted(record, *, source_sha, package_sha256, version, agent_sha256):
    """Raise ValueError unless both journeys match independently supplied pins."""
    for value, size in ((source_sha, 40), (package_sha256, 64), (agent_sha256, 64)):
        require(isinstance(value, str) and re.fullmatch(f"[a-f0-9]{{{size}}}", value), "invalid pin")
    require(isinstance(version, str) and re.fullmatch(r"\d+\.\d+\.\d+", version)
            and version != "0.0.0", "invalid release version")
    require(type(record) is dict and type(record.get("passes")) is list
            and len(record["passes"]) == 2, "missing desktop passes")
    expected = {
        "schema": SCHEMA,
        "mode": "hosted",
        "target": TARGET,
        "source_sha": source_sha,
        "package_sha256": package_sha256,
        "agent_sha256": agent_sha256,
        "version": version,
        "host": HOST,
        "passed": True,
        "temporary_tree_removed": True,
        "passes": [],
    }
    previous = 0
    for step, receipt in enumerate(record["passes"], 1):
        revisions = receipt.get("revisions") if type(receipt) is dict else None
        require(type(revisions) is list and len(revisions) == 2
                and all(type(n) is int and 0 < n < 2**63 for n in revisions)
                and previous <= revisions[0] < revisions[1], "non-advancing desktop revisions")
        previous = revisions[1]
        expected["passes"].append({
            **expected_ui(step),
            "revisions": revisions,
            "requests": ["startup", "manual"],
            "parsed_files": [4 if step == 1 else 0, 1],
            "trusted_tokens": 291_000 if step == 1 else 326_000,
            "ports_owned": True,
            "ports_closed": True,
            "job_retired": True,
            "descriptor_absent": True,
            "wal_bytes": 0,
        })
    # JSON comparison also rejects true for 1, unknown fields and reordered passes.
    require(canonical(record) == canonical(expected), "wrong Windows desktop evidence")
