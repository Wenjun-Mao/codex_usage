"""Synthetic producer inputs for qualification protocol tests only."""
from hashlib import sha256

from native_collector_fixture import native_collector_proof
from release_tooling_support import load_tool

runtime = load_tool("release.native_runtime")
policy = load_tool("release.policy")


def results(names):
    return "".join(f"test {case} ... ok\n" for case in names) + (
        f"test result: ok. {len(names)} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; "
        "finished in 0.01s\n")


def native_cases(target):
    return {"schema": 1, "target": target, "runs": {
        "workspace": results(["fresh_and_existing_profiles_block_prepared_and_reopened_legacy_writers",
            "pre_speed_checkpoint_requires_verified_replay_then_resumes",
            "missing_speed_fields_do_not_override_unknown_or_conflicting_state",
            "pre_speed_replay_cannot_publish_a_different_prefix",
            "pending_adoption_finishes_on_either_side_of_receipt_publication",
            "missing_changed_or_wrong_state_never_rebacks_up_the_current_ledger",
            "backup_includes_committed_wal_and_excludes_later_native_changes",
            "failed_verification_preserves_the_unadopted_database_and_partial_copy",
            "surviving_handles_lose_authority_on_owner_drop",
            "privacy::tests::receipt_publication_consumes_only_the_winning_candidate",
            "rollout::tests::pristine_header_is_rechecked_after_read_only_inspection",
            "managed_startup_rechecks_selection_after_admission_with_or_without_editor",
            "tied_weekly_markers_paint_in_first_seen_series_order",
            "managed_settings_lock_blocks_startup_setup_and_retirement",
            "interrupted::pristine_existing_wal_or_zero_length_file_is_adopted_in_place",
            "interrupted::empty_looking_files_with_metadata_or_extra_bytes_are_not_fresh",
            "interrupted::empty_header_with_unexplained_sidecar_data_is_preserved",
            "interrupted::one_page_main_does_not_hide_committed_foreign_wal_data",
            "interrupted::pristine_wal_cannot_replace_an_adopted_ledger",
            "interrupted::hard_linked_pending_receipt_is_never_trusted_or_unlinked",
            "every_non_report_table_refuses_all_legacy_dml_even_without_rows",
            *sorted(load_tool("release.native_tests").workspace_additions(target)),
            *(f"fixture_{i}" for i in range(370))]),
        "marketplace": results(["identity_is_build_and_selector_only",
            "absent_feature_invalid_selectors_and_forgotten_markers_never_adopt",
            "standard_settings_control_and_detached_reset",
            "stale_selection_cannot_redirect_adoption_or_overwrite_setup",
            "transient_launch_initializes_missing_settings_without_rewriting_existing_selection",
            "home_spelling_requires_the_same_unlinked_directory",
            "direct_managed_startup_preserves_absent_and_existing_settings",
            "managed_probe_uses_selected_home_and_an_authoritative_override",
            "audit_and_settings_are_not_arbitrary_output_grants",
            "api::vscode_controls_launch_api_and_legacy_import_stay_in_scope"]),
        "upgrade": results(["released_collector_is_fenced_but_snapshot_dashboard_still_renders"]),
    }}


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
    else:
        checks = load_tool("release.native_tests")
        scenarios = {}
        for name, (cases, reports, commands, exports) in checks.REPORT_COUNTS.items():
            keys = checks.CALENDAR_RANGES if name in {"mixed", "history"} else set()
            scenarios[name] = {"cases": cases, "reports": reports, "commands": commands + 2 * len(keys),
                               "exports": exports, "failed": 0, "calendar": {key: [1, 1] for key in keys}}
        records["native-reports.json"] = {"schema": 1, "collector_sha256": digest, "scenarios": scenarios}
    return {key: policy.canonical(value) for key, value in records.items()}
