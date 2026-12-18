"""Verify the real cargo test summaries; optional oracle cases are never wins."""
import json
import re

from .policy import canonical, require

EVIDENCE = "rust-tests.json"
REPORTS = "native-reports.json"
STARTUP_CASES = {
    "Windows tilde homes use the profile for both separators, never the workspace",
    "tilde settings and environment homes resolve under the same profile",
    "activation, dashboard and polling share one launch throughout backup and verification",
    "a bounded startup timeout keeps the original launch for late authenticated ownership",
    "automatic startup cannot replay a stale home selection",
    "native refusal after a concurrent home switch never falls back to unguarded startup",
    "stale setup and service confirmations cannot change the new selection",
    "a selection change during discovery invalidates the previous healthy collector",
    "ownership replacement during service preflight preserves the registration",
    "a confirmed handoff can wait for one long upgrade without a concurrent launch",
    "a late replacement cannot complete handoff after an apparently successful capture",
    "native verification refusals preserve the recovery action without diagnostic paths",
    "activation stays responsive through adoption and service cancellation never grants removal",
    "a failed initial upgrade leaves the action visible without a background modal",
}
# Comparisons, rendered reports, non-calendar command links, CSV pairs.
CALENDAR_RANGES = {"all", "month", "recent", "today", "blankRange"}
REPORT_COUNTS = {
    "mixed": (58, 35, 4170, 20), "history": (70, 46, 7852, 20),
    "partial": (24, 16, 3442, 4), "weekly": (22, 14, 2126, 4), "empty": (3, 1, 34, 1),
}


def validate_native_reports(files, package):
    require(package["target"] == "darwin-arm64" and REPORTS in files, "Missing packaged report comparisons")
    data = json.loads(files[REPORTS])
    require(isinstance(data, dict) and isinstance(data.get("scenarios"), dict), "Missing report scenarios")
    scenarios = {}
    for name, (cases, reports, commands, exports) in REPORT_COUNTS.items():
        record = data["scenarios"].get(name)
        calendar = record.get("calendar") if isinstance(record, dict) else None
        keys = CALENDAR_RANGES if name in {"mixed", "history"} else set()
        require(isinstance(calendar, dict) and calendar.keys() == keys, "Incomplete calendar comparisons")
        for counts in calendar.values():
            require(isinstance(counts, list) and len(counts) == 2
                    and all(type(count) is int and 0 < count <= 100_000 for count in counts)
                    and counts[0] == counts[1], "Invalid calendar command pair")
            commands += sum(counts)
        scenarios[name] = {"cases": cases, "reports": reports, "commands": commands,
                           "exports": exports, "failed": 0, "calendar": calendar}
    expected = {"schema": 1, "collector_sha256": package["collector_sha256"], "scenarios": scenarios}
    require(files[REPORTS] == canonical(expected), "Incomplete or foreign packaged report comparisons")
    return expected


REQUIRED = {
    "workspace": {"fresh_and_existing_profiles_block_prepared_and_reopened_legacy_writers",
                  "tied_weekly_markers_paint_in_first_seen_series_order",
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
                  "managed_settings_lock_blocks_startup_setup_and_retirement",
                  "interrupted::pristine_existing_wal_or_zero_length_file_is_adopted_in_place",
                  "interrupted::empty_looking_files_with_metadata_or_extra_bytes_are_not_fresh",
                  "interrupted::empty_header_with_unexplained_sidecar_data_is_preserved",
                  "interrupted::one_page_main_does_not_hide_committed_foreign_wal_data",
                  "interrupted::pristine_wal_cannot_replace_an_adopted_ledger",
                  "interrupted::hard_linked_pending_receipt_is_never_trusted_or_unlinked",
                  "every_non_report_table_refuses_all_legacy_dml_even_without_rows"},
    "marketplace": {"identity_is_build_and_selector_only",
                    "absent_feature_invalid_selectors_and_forgotten_markers_never_adopt",
                    "standard_settings_control_and_detached_reset",
                    "stale_selection_cannot_redirect_adoption_or_overwrite_setup",
                    "transient_launch_initializes_missing_settings_without_rewriting_existing_selection",
                    "home_spelling_requires_the_same_unlinked_directory",
                    "direct_managed_startup_preserves_absent_and_existing_settings",
                    "managed_probe_uses_selected_home_and_an_authoritative_override",
                    "audit_and_settings_are_not_arbitrary_output_grants",
                    "api::vscode_controls_launch_api_and_legacy_import_stay_in_scope"},
    "upgrade": {"released_collector_is_fenced_but_snapshot_dashboard_still_renders"},
}
SUMMARY = re.compile(r"^test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored; "
                     r"(\d+) measured; (\d+) filtered out;", re.MULTILINE)


def summarize(raw, group, target):
    summaries = [tuple(map(int, row)) for row in SUMMARY.findall(raw)]
    require(summaries and all(not (failed or measured or filtered)
            for _, failed, _, measured, filtered in summaries), "Incomplete native test results")
    passed = re.findall(r"^test (.+?) \.\.\. ok$", raw, re.MULTILINE)
    ignored = re.findall(r"^test (.+?) \.\.\. ignored(?:, [^\n]*)?$", raw, re.MULTILINE)
    expected_passed = sum(row[0] for row in summaries)
    expected_ignored = sum(row[2] for row in summaries)
    missing = sorted(REQUIRED[group] - set(passed))
    require(len(passed) == expected_passed and len(ignored) == expected_ignored and not missing,
            f"Missing native test cases ({target}/{group}): passed {len(passed)}/{expected_passed}, "
            f"ignored {len(ignored)}/{expected_ignored}, missing required names: {missing}")
    floor = 345 if target == "win32-x64" else 363
    require(len(passed) >= (floor if group == "workspace" else len(REQUIRED[group])),
            "Native suite below qualified baseline")
    require(len(ignored) <= (34 if group == "workspace" else 0), "Unexpected ignored native cases")
    return {"passed": len(passed), "optional_not_run": sorted(ignored), "suites": len(summaries)}


def validate_native_tests(files, target):
    require(EVIDENCE in files, "Missing Rust test logs")
    data = json.loads(files[EVIDENCE])
    require(isinstance(data, dict) and data.get("target") == target
            and type(data.get("schema")) is int and data["schema"] == 1
            and isinstance(data.get("runs"), dict) and set(data["runs"]) == set(REQUIRED)
            and all(isinstance(raw, str) for raw in data["runs"].values())
            and files[EVIDENCE] == canonical(data), "Invalid Rust test evidence")
    return {group: summarize(raw, group, target) for group, raw in data["runs"].items()}
