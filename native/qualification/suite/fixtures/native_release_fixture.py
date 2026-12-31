"""Synthetic producer inputs for qualification protocol tests only."""
from hashlib import sha256

from native_collector_fixture import native_collector_proof
from importlib import import_module as load_tool

runtime = load_tool("release.native_runtime")
policy = load_tool("release.policy")


def results(names):
    return f"running {len(names)} tests\n" + "".join(f"test {case} ... ok\n" for case in names) + (
        f"test result: ok. {len(names)} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; "
        "finished in 0.01s\n")


def native_cases(target):
    suites = load_tool("release.native_tests").required_cases(target)
    return {"schema": 2, "target": target, "runs": {
        group: results(sorted(names)) for group, names in suites.items()}}


def windows_desktop(data, version, source, digest):
    verifier = runtime.desktop_verifier()
    return {"schema": verifier.SCHEMA, "mode": "hosted", "target": "win32-x64",
        "source_sha": source, "package_sha256": sha256(data).hexdigest(), "agent_sha256": digest,
        "version": version, "host": verifier.HOST, "passed": True, "temporary_tree_removed": True,
        "passes": [{**verifier.expected_ui(i), "revisions": [2*i, 2*i+1],
                    "requests": ["startup", "manual"], "parsed_files": [4 if i == 1 else 0, 1],
                    "trusted_tokens": 291_000 if i == 1 else 326_000,
                    "ports_owned": True, "ports_closed": True, "job_retired": True,
                    "descriptor_absent": True, "wal_bytes": 0} for i in (1, 2)]}


def platform_evidence(data, target, source):
    collector = native_collector_proof(target)
    digest = collector["collector_sha256"]
    engine = {"version": "3.54.1", "source_id": runtime.SQLITE_SOURCE,
              "compile_options": ["ENABLE_DBSTAT_VTAB", "THREADSAFE=1"],
              "binding": "rusqlite (bundled)", "runtime": "rust", "managed_rollout": True,
              "collector_version": source["version"]}
    blocked = {"outcome": "partial", "log_frames": 10, "checkpointed_frames": 2}
    records = {"collector-native.json": collector, "rust-tests.json": native_cases(target),
        "native-runtime.json": {"contract": "native-runtime-v1", "rustc": runtime.RUST_VERSION,
            "target": target, "format": runtime.FORMATS[target], "triple": runtime.TRIPLES[target],
            "imports": ["kernel32.dll" if target == "win32-x64" else "/usr/lib/libSystem.B.dylib"],
            "cargo_lock_sha256": runtime.lock_digest(), "engine": engine, "collector_sha256": digest},
        "sqlite-maintenance.json": {"contract": "collector-wal-http-v1", "collector_sha256": digest,
            "runtime": dict(engine, managed_rollout=False), "blocked": blocked, "restarted": blocked,
            "completed": {"outcome": "reclaimed", "wal_before": 1024, "wal_after": 0},
            "source_unchanged": True, "records_equal": True, "integrity": "ok", "synthetic_probe": True}}
    if target == "win32-x64":
        records["windows-desktop.json"] = windows_desktop(data, source["version"], source["sha"], digest)
    checks = load_tool("release.native_tests")
    scenarios = {}
    for name, (cases, reports, commands, exports) in checks.REPORT_COUNTS.items():
        keys = checks.CALENDAR_RANGES if name in {"mixed", "history"} else set()
        scenarios[name] = {"cases": cases, "reports": reports, "commands": commands + 2 * len(keys),
                           "exports": exports, "failed": 0, "calendar": {key: [1, 1] for key in keys}}
    records["native-reports.json"] = {"schema": 2, "contract": "ledger-facts+replay", "collector_sha256": digest, "scenarios": scenarios}
    return {key: policy.canonical(value) for key, value in records.items()}
