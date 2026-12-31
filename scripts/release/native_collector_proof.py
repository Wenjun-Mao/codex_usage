"""Require a direct Rust owner and exact, independently checked capture work."""
import json

from .policy import canonical, digest, require


def _unique(pairs):
    fields = dict(pairs)
    require(len(fields) == len(pairs), "Duplicate collector proof field")
    return fields


def _exact(actual, expected, label):
    # In particular, JSON true is neither a count of one nor a PID.
    require(canonical(actual) == canonical(expected), f"Invalid native collector {label}")


def _capture(proof, stage, run, count, previous):
    row = proof.get(stage)
    require(isinstance(row, dict), f"Missing native collector {stage}")
    appended = stage in ("append", "restart_append")
    cold = stage == "cold"
    parsed = 12 if cold or appended else 0
    for field in ("agent_pid", "ledger_revision", "corpus_bytes", "source_bytes_read"):
        require(type(row.get(field)) is int and 0 <= row[field] < 2**63,
                f"Invalid native collector {stage} {field}")
    size = row["corpus_bytes"]
    before = previous["corpus_bytes"] if previous else 0
    delta = size - before
    require(row["agent_pid"] > 0 and row["ledger_revision"] > 0,
            f"Missing native collector {stage} ownership")
    if previous:
        require(row["ledger_revision"] > previous["ledger_revision"],
                f"Stale native collector {stage} revision")
        require((row["agent_pid"] != previous["agent_pid"]) == (stage == "restart"),
                f"Unexpected native collector {stage} owner")
    if parsed:
        require(0 < delta <= row["source_bytes_read"] and
                (cold or row["source_bytes_read"] < before),
                f"Invalid native collector {stage} work")
    else:
        require(delta == row["source_bytes_read"] == 0,
                f"Native collector {stage} reread unchanged sources")
    _exact(row, {
        "capture_run_id": run, "ledger_revision": row["ledger_revision"],
        "agent_pid": row["agent_pid"],
        "request_kind": "startup" if stage in ("cold", "restart") else "manual",
        "completed_events": count, "total_tokens": count * 700,
        "corpus_bytes": size, "checkpoint_bytes": size,
        "source_bytes_read": row["source_bytes_read"], "parse_bytes": delta,
        "files_parsed": parsed, "files_full_parsed": 12 if cold else 0,
        "files_appended": 12 if appended else 0, "files_reused": 12 - parsed,
        "pending_files": 0, "pending_bytes": 0, "file_errors": 0, "append_fallbacks": 0,
        "coverage_complete": True, "oracle_equal": True,
    }, stage)
    return row


def validate_collector_proof(files, package):
    raw = files.get("collector-native.json")
    require(isinstance(raw, (bytes, str)), "Missing native collector proof")
    proof = json.loads(raw, object_pairs_hook=_unique)
    require(isinstance(proof, dict), "Invalid native collector proof")
    target = package["target"]
    platform = {"darwin-arm64": ("darwin", "arm64"), "win32-x64": ("win32", "x86_64")}
    require(target in platform and (proof.get("sys_platform"), proof.get("machine")) == platform[target],
            "Native collector proof target mismatch")
    require(digest(proof.get("collector_sha256")) == package["collector_sha256"],
            "Native collector proof/executable mismatch")
    stages = (("cold", 12000), ("unchanged", 12000), ("append", 12012),
              ("restart", 12012), ("restart_append", 12024))
    previous = None
    for run, (stage, count) in enumerate(stages, 1):
        previous = _capture(proof, stage, run, count, previous)
    fixed = {key: value for key, value in proof.items() if key not in
             {"collector_sha256", "sys_platform", "machine", *dict(stages)}}
    _exact(fixed, {
        "contract": "collector-native-http-v2", "accounting": "synthetic-rows+negative-controls", "engine": "native-rust",
        "synthetic_probe": True,
        "method_names": ["account/rateLimits/read", "account/read", "account/usage/read", "initialize"],
        "checks": {
            "direct_owner": True, "single_process_audit": True, "second_writer_refused": True,
            "clean_shutdown": True, "sources_unchanged": True, "warm_report": True,
            "csv_exact": True, "storage_exact": True, "stale_action_rejected": True,
            "history_opened": True, "restart_csv_equal": True, "integrity": "ok",
        },
        "migration": {
            "schema_before": 5, "schema_after": 7, "backup_verified": True,
            "coverage_complete": True, "usage_equal": True, "speed_facts": 20,
            "retired_transfer_routes": "rejected", "preserved_files": 6,
        },
        "cleanup": {"forced_timeout": True, "collector_observed_alive": True,
                    "collector_observed_exited": True},
    }, "contract or acceptance checks")
    return proof
