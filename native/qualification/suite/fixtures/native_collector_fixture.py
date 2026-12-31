"""Synthetic qualification receipt for the packaged Rust collector."""
from hashlib import sha256


def native_collector_proof(target):
    def capture(run, pid, count, *, appended=False):
        cold = run == 1
        parsed = 12 if cold or appended else 0
        size = 21_500_000 + (count - 12_000) * 1800
        return {
            "capture_run_id": run, "ledger_revision": run * 3, "agent_pid": pid,
            "request_kind": "startup" if run in (1, 4) else "manual",
            "completed_events": count, "total_tokens": count * 700,
            "corpus_bytes": size, "checkpoint_bytes": size,
            "parse_bytes": size if cold else parsed * 1800,
            "source_bytes_read": size + 1_600_000 if cold else parsed * 265_000,
            "files_parsed": parsed, "files_full_parsed": 12 if cold else 0,
            "files_appended": 12 if appended else 0, "files_reused": 12 - parsed,
            "pending_files": 0, "pending_bytes": 0, "file_errors": 0,
            "append_fallbacks": 0, "coverage_complete": True, "oracle_equal": True,
        }

    return {
        "contract": "collector-native-http-v2", "accounting": "synthetic-rows+negative-controls", "engine": "native-rust",
        "collector_sha256": sha256(b"collector-" + target.encode()).hexdigest(),
        "sys_platform": "darwin" if target == "darwin-arm64" else "win32",
        "machine": "arm64" if target == "darwin-arm64" else "x86_64",
        "synthetic_probe": True,
        "method_names": ["account/rateLimits/read", "account/read", "account/usage/read", "initialize"],
        "cold": capture(1, 100, 12000),
        "unchanged": capture(2, 100, 12000),
        "append": capture(3, 100, 12012, appended=True),
        "restart": capture(4, 200, 12012),
        "restart_append": capture(5, 200, 12024, appended=True),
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
    }
