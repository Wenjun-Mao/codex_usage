# Product test retirement audit | 2026-12-31

Scope: Codex Usage on the 3.1.5 source line with the
[comparison fixes](2026-12-31-testing-quality.md), before 3.2.0.
Local qualification only. See [ADR 0081](../adr/0081-native-test-standard.md)
and the [current testing standard](../testing.md).

## Coverage and decisions

The retired product suite contained 3,254 collected cases, including
parameters, from 1,670 test functions in 277 modules plus 25 helper files.
The table accounts for all modules by their primary responsibility. A row
does **not** mean every old parameter was ported. The useful unit of coverage
is a product or release contract, not a Python function or an assertion count.
Old implementation details, duplicated checks and pre-Rust machinery are
intentionally absent. The pre-change sources are in Git; there is no second
inventory to run, synchronize or regenerate.

| Area | Modules | Functions | Cases | Decision and example witness |
| --- | ---: | ---: | ---: | --- |
| Agent, ownership, locks | 21 | 93 | 133 | Native API, stale owners, privacy, WAL and child-lifetime checks; drop Python worker, parent bootstrap and scheduler internals. `idle_health_matches_status_and_prevents_a_second_owner_until_shutdown` |
| Allowance | 39 | 238 | 428 | Account, dashboard, paginated history, render and cost-prefix contracts; drop store layout and Python cache call assertions. Does not prove repricing is avoided. `gaps::fractional_window_owns_each_subsecond_capture_in_order` |
| Money and rates | 8 | 23 | 37 | Independent charges, credit and rate boundaries, repricing and immutable event counts, plus CSV against ledger facts. `quota_only_refresh_updates_the_meter_without_rebilling_any_response` |
| Usage navigation | 19 | 120 | 205 | Chart and query selection, calendar edge cases, invalid navigation, overlay and JS-off browser journeys; omit obsolete lazy object shape. `composition::explorer_cutoff_uses_exact_selected_units` |
| Agent CLI and storage | 10 | 68 | 76 | CLI output and error paths, role detail, guarded maintenance, storage coverage, cached and selected trees. `export_contract::completed_partial_and_unknown_storage` |
| Rankings and value | 13 | 80 | 97 | Compare by selected unit before limiting, costs with partial prices, ties and omitted totals. Real fixtures and deliberate wrong DOM and CSV. `cost_ranks_before_the_limit_and_reconciles_with_explorer` |
| Collector and lifecycle | 38 | 230 | 415 | Incremental versus fresh and fixed facts, continuation replacement, moved files, task identity, ownership, cache conversion and recovery. Retire Python parser and actor specifics. `many_small_batches_converge_to_full_projection` |
| Images | 6 | 25 | 27 | Receipt identity, ownership, missing assets, incremental repair, effective cost and exports; keep audio under separate native cases. `historical_images_survive_checkpoint_repair_and_incremental_append` |
| Ledger and migration | 13 | 67 | 224 | Schema inventory, 41 table x 3 write controls, locks across processes, backup, rollback and the actual released writer fence. Platform-specific privacy stays platform-specific. `separate_process_observes_refresh_and_sqlite_writer_locks` |
| Models and roles | 4 | 12 | 14 | Marker, legend, label and color identity in both modes, selected date and filtered series plus browser overflow. `visual/identity.mjs` |
| Paged history | 9 | 71 | 108 | Page gaps, forks, ownership, rebuilds and replicas including append and re-open on the same durable data. `appended_counters_preserve_forks_projects_and_page_gaps` |
| Speed | 11 | 56 | 114 | Timing facts, stale and unknown points, ranges, recovery and real webview commands. No older Python speed calculators. `timing_recovery_is_bounded_and_does_not_change_language_or_charges` |
| Native process lifecycle | 4 | 19 | 42 | Collector child, job, deadline and cancellation behavior through the native binaries and package. Old mocked Python handle sequences are not the native contract. `native/crates/probe` |
| Rendering, themes and hosts | 17 | 92 | 269 | Browser inventory, screenshots, event timing and whole-process evidence; native signal interruption, controls and handoff. Drop retired Python renderer, obsolete latency probe phases and UI source assertions. `suite/core/handoff.test.mjs` |
| Release and package | 22 | 158 | 464 | Archive and runtime inputs, metadata, native runtime, retained synthetic facts, host, ledger checkpoint and execution receipts. Real builds plus rejection tests, no old frozen Python executable. `suite/core/evidence.test.mjs` |
| Publication | 17 | 148 | 357 | Offline release workflow, intent journal and custody, once-only operations, receipts and preflight. No independent live release or transport claim; no snapshot of every admin CLI flag. `suite/core/coordinator.test.mjs` |
| Prose and old documentation | 9 | 54 | 76 | Keep version/date alignment and historical decisions, retire prose, file length and previous migration task assertions. Retired transfer endpoints still checked on the package. `suite/metadata/contracts.test.mjs` |
| Python-only performance machinery | 17 | 116 | 168 | Retire worker pools, parallel experiments, old benchmarks, allocations and Python function-call counts. Keep bounded parsing, equality, no-op work and workload checks against actual Rust output. `timing_recovery_is_bounded_and_does_not_change_language_or_charges` |
| **Total** | **277** | **1,670** | **3,254** | |

Witnesses are searchable Rust test names or paths. `suite/` and `visual/`
are relative to [native/qualification](../../native/qualification/).

<details>
<summary>Source module index, by area (stems of tests/test_*.py)</summary>

**Agent, ownership, locks**: `agent_api`, `agent_client`, `agent_ledger`, `agent_local_data`, `agent_operations`, `agent_parent`, `agent_private_files`, `agent_rebuild_queue`, `agent_runtime`, `agent_schedule`, `agent_service`, `agent_settings`, `agent_sqlite_runtime`, `agent_storage_maintenance`, `agent_wal_integration`, `agent_worker_bootstrap`, `codex_executable_discovery`, `collector_smoke_environment`, `collector_smoke_owner`, `darwin_process_identity`, `guardian_ownership`.

**Allowance**: `allowance_analytics`, `allowance_capture_report`, `allowance_cost_pace`, `allowance_credit_rendering`, `allowance_credits`, `allowance_cycle`, `allowance_diagnostics`, `allowance_display_authority`, `allowance_display_history`, `allowance_display_rendering`, `allowance_evidence_loading`, `allowance_freshness`, `allowance_history_capture_references`, `allowance_history_navigation`, `allowance_index`, `allowance_live_source_index`, `allowance_meter_rendering`, `allowance_native_observation`, `allowance_observations`, `allowance_on_demand`, `allowance_on_demand_api`, `allowance_on_demand_boundaries`, `allowance_ordered_costs`, `allowance_pace`, `allowance_pace_cache`, `allowance_pace_evidence`, `allowance_pace_layout`, `allowance_pace_wording`, `allowance_plain_prefix`, `allowance_protocol`, `allowance_publication_upgrade`, `allowance_recovery`, `allowance_recovery_receipts`, `allowance_replacement_guards`, `allowance_report_codec`, `allowance_reset_boundaries`, `allowance_reset_economics`, `allowance_stale_task_snapshot`, `allowance_window_cache`.

**Money and rates**: `auto_review_pricing`, `frozen_monetary_parity`, `pricing`, `pricing_gpt_5_6_reduction`, `pricing_gpt_6_1_terra`, `pricing_terra_retained`, `token_usage`, `valued_aggregation`.

**Usage navigation**: `breakdown_extension`, `breakdown_hover_numbers`, `breakdown_layout_snapshot`, `breakdown_layouts`, `breakdown_lazy_display`, `breakdown_meter_cache`, `breakdown_navigation_work`, `breakdown_overlay`, `breakdown_review_regressions`, `breakdown_unified`, `custom_ranges_agent_activity`, `range_cache_public_contract`, `range_cache_queries`, `report_breakdown`, `report_breakdown_balances`, `report_command_breakdown`, `usage_breakdown`, `usage_breakdown_api`, `usage_detail_columns`.

**Agent CLI and storage**: `cli`, `cli_transitions`, `companion_storage`, `companion_usage`, `report_storage`, `storage_amplification`, `storage_cli_reporting`, `storage_content_analysis`, `storage_insights`, `storage_metadata_resilience`.

**Rankings and value**: `comparison_ranking`, `project_breakdown_html`, `project_continuity`, `project_economics`, `project_economics_oracle`, `project_transition_evidence`, `project_transitions`, `report_economics_wiring`, `report_project_coverage`, `report_project_economics_ui`, `report_valuation_optimization`, `report_view`, `reporting_html`.

**Collector and lifecycle**: `cache_append_scheduling`, `cached_ownership_handoff`, `capture_preparation_work`, `continuation_dependencies`, `continuation_prefix`, `continuation_rebind`, `discovery`, `eval_lookup_marker`, `history_dependency_checkpoints`, `history_dependency_invalidation`, `history_quota_journal`, `history_upgrade_discovery`, `history_upgrade_relocation`, `incremental_acceptance_contract`, `incremental_history`, `incremental_transitions`, `parse_project_identity`, `parser_aggregation`, `parser_append`, `parser_equivalence_empty_oracle`, `parser_equivalence_tool`, `parser_project_attribution`, `parser_relevance_gate`, `pinned_ledger_cache_identity`, `rebuild_authority`, `retained_replica_accounting`, `session_cache`, `session_cache_append`, `session_cache_concurrency`, `session_cache_generations`, `session_cache_queries`, `session_cache_schema_v5`, `session_files`, `session_generation`, `session_inventory_fallback_keys`, `spawn_sqlite_isolation`, `threads`, `usage_context_archive_race`.

**Images**: `image_aggregation`, `image_backfill`, `image_capture_ledger`, `image_models`, `image_pricing`, `image_reporting`.

**Ledger and migration**: `ledger_generation_identity`, `ledger_migration`, `ledger_repair_snapshot`, `ledger_source_relocations`, `ledger_usage_ranges`, `ledger_writer_contention`, `ledger_writer_contract`, `ledger_writer_maintenance`, `ledger_writer_privacy`, `sqlite_privacy_linux`, `sqlite_privacy_locks`, `sqlite_temp_lifecycle`, `sqlite_wal_maintenance`.

**Models and roles**: `model_category_details`, `model_chart_identity`, `model_design_compatibility`, `model_presentation`.

**Paged history**: `paginated_capture`, `paginated_history`, `paginated_lineage`, `paginated_opening_gap`, `paginated_ownership`, `paginated_rebuild`, `paginated_replica_guards`, `paginated_replicas`, `paginated_upgrade_rebuild`.

**Speed**: `speed_agent_snapshot`, `speed_capture`, `speed_chart`, `speed_ingestion_harness`, `speed_metadata_reuse`, `speed_payload_parity`, `speed_projection`, `speed_queries`, `speed_recovery`, `speed_tooltip_harness`, `speed_webview_harness`.

**Native process lifecycle**: `process_tree`, `process_tree_interruption`, `process_tree_job_ownership`, `process_tree_launch_interruption`.

**Rendering, themes and hosts**: `browser_provenance`, `hosted_timing_policy`, `hover_dispositions`, `hover_input_probe`, `hover_measurements`, `hover_observation`, `hover_process`, `hover_proof_revalidation`, `marketplace_screenshot`, `native_cdp`, `native_hover_probe`, `native_pointer_frames`, `native_signal_publication`, `theme_transport`, `visual_hover_supervision`, `visual_qualification`, `webkit_process_sample`.

**Release and package**: `extension_qualification_reporter`, `github_actions_workflow`, `macos_package_runtime`, `native_collector_proof`, `native_notices`, `native_qualified_input`, `native_release`, `packaged_native_smoke`, `packaged_speed_smoke`, `packaged_sqlite_runtime`, `packaged_wal_smoke`, `qualification_runtime`, `qualification_transport`, `qualified_artifacts`, `sqlite_release_contract`, `sqlite_runtime_posix`, `sqlite_runtime_sources`, `sqlite_runtime_windows`, `test_inventory`, `verify_vsix_archive`, `windows_build_toolchain`, `retirement_case_amendment`.

**Publication**: `journal_dispositions`, `latency_admin`, `latency_bindings`, `latency_context`, `latency_qualification`, `publication_history`, `publication_intent`, `publication_journal`, `publication_validation`, `release_process_coordinator`, `release_process_preflight`, `release_process_receipts`, `release_process_runs`, `release_process_state`, `release_publication`, `release_timeline`, `review_qualification_runtime`.

**Prose and old documentation**: `append_cache_docs`, `parallel_cache_docs`, `project_role_model_docs`, `python_source_size`, `release_history`, `storage_amplification_docs`, `task_7_verification_contract`, `task_transfer_docs`, `task_transfer_retirement`.

**Python-only performance machinery**: `benchmark_allowance_scope`, `collector_benchmark_inputs`, `collector_parallel_proof`, `collector_runtime_experiment`, `dashboard_preparation`, `dashboard_work_contract`, `parallel_acceptance_scripts`, `parallel_cache_equivalence`, `parallel_cache_process_overlap`, `parallel_cache_recovery`, `parallel_execution`, `parallel_qualification_proofs`, `parallel_report_equivalence`, `parallel_transition_equivalence`, `performance_timing`, `preparation_allocations`, `profiler_capabilities`.

</details>

## Rust audit

Parsed Rust test functions by syntax, then compared discovery with completed
runs. The resulting 858 directly declared tests in 211 files have distinct
function names. 27 delegate assertions to helpers; the review included those
helpers. All 858 names occur in the combined executed inventories. The 861
distinct qualified names include three additional module paths to the same
definitions. Platform and feature variants generate separate executions; they
are not additional unique behavior. This is test inventory coverage, **not**
line, branch or mutation coverage.

| Crate | Test-bearing files | Definitions | Delegate assertions |
| --- | ---: | ---: | ---: |
| account | 6 | 22 | 8 |
| agent | 13 | 45 | 4 |
| chart | 7 | 29 | 0 |
| cli | 7 | 32 | 1 |
| companion | 6 | 18 | 1 |
| dashboard | 23 | 126 | 4 |
| fleet | 14 | 51 | 3 |
| ingest | 24 | 135 | 0 |
| ledger | 19 | 66 | 1 |
| legacy | 5 | 19 | 0 |
| metrics | 12 | 53 | 4 |
| probe | 12 | 26 | 0 |
| profile | 4 | 5 | 0 |
| query | 7 | 10 | 0 |
| signals | 22 | 105 | 0 |
| storage | 8 | 18 | 0 |
| view | 3 | 8 | 0 |
| web | 3 | 11 | 0 |
| root | 16 | 79 | 1 |
| **Total** | **211** | **858** | **27** |

- Removed duplicate test inclusions from the nested pricing and estimate
  modules. Four allowance checks now run directly under `gaps`; preserve
  the explicit mapping for earlier retirement evidence. The 196 named Rust
  witnesses for the earlier 413 decisions are still required.
- Five process helpers used to appear as passing tests even when no child
  action was requested. They now run within the parent scenarios. Production
  feature and released-writer tests are separate required groups. The prior
  Mac workspace showed 34 ignores; the new qualified runs have none.
- Retired live comparisons to the Python agent, reference HTML and other
  duplicate calculators. Keep hand-computed money, fixed historical ingestion
  facts, restart/full-rebuild comparisons, and independent raw-ledger checks
  on the packaged report. The actual released writer is an upgrade subject,
  not an oracle. The host and release drivers still use Python.
- Require names and complete successful execution, not just counts. Check
  results against [reviewed inventories](../../native/qualification/suite/).
  Verify extension execution via its test reporter. Fail on missing or
  extra cases, duplicate identities, skips, missing targets or truncated runs.

### Disposition of the 34 former Mac workspace ignores

The old ignore count describes a normal workspace run; it does not imply
those tests had never run in special jobs. Counts below are old inputs,
not additional claims about the number of replacements.

| Owner | Former ignores | Decision |
| --- | ---: | --- |
| Agent | 1 | Check real idle and second-owner behavior. Retire the old Python RPC process comparison. |
| CLI | 9 | Two CLI snapshots and six export contracts now run by default. Browser and package tests cover UI; drop Python tab HTML equality. |
| Companion | 1 | Check selection binding and stale jobs directly against the native snapshot. |
| Fleet | 1 | Keep the native gzip, projection, import and rollback contracts. Drop live round trips through a second implementation. |
| Ingest | 4 | Compare incremental and full capture, append and replacement with fixed counts. Remove an obsolete bidirectional writer expectation. |
| Released inputs | 4 | Run logical-slot and overlap fixtures plus native repair, replica and raw-recovery cases. Do not promise an older writer can resume after adoption. |
| Ledger | 3 | Check fresh objects, real cross-process locking and adoption. Drop bidirectional database writing after the writer fence. |
| Released writer | 1 | Required separate upgrade build using the archived writer, including snapshot rendering and refusal of writes after migration. |
| Legacy import | 5 | Retain native precedence, union, atomic failure and retry. Exercise historical images and append after repair. |
| Signals | 4 | Reopen and settle pending image calls and restore page gaps. Compare independent totals, not alternating Python and native writers. |
| Storage | 1 | Check the selected append, unchanged peers and incomplete bytes against real native analysis. |

The additional production build is intentional. Deduplicating selectors
across the three groups gives 854 Mac and 785 Windows names. Each platform
executes eight of its names in two different build configurations.

## Measured time

Warmed local runs, with dependencies and build outputs already present.
The baseline is the earlier native qualification plus the previous
[full Python run](2026-12-31-testing-quality.md), added sequentially.
The replacement includes native, metadata and release-tool checks in one
timed process. These are different suites, not a same-code speed benchmark.

| Machine and step | Before | After |
| --- | ---: | ---: |
| Mac Rust (workspace + production + upgrade) | 823 + 14 + 1 in 44.92 s | 841 + 20 + 1 in 50.47 s |
| Mac Python product and tooling suite | 3,254 in 124.95 s | retired |
| Mac Node metadata + release tools | included above where applicable | 9 + 65 in 0.17 + 4.89 s |
| **Mac sequential comparison** | **169.87 s** | **55.56 s** |
| Windows Rust (workspace + production + upgrade) | 758 + 12 + 1 in 130.56 s | 774 + 18 + 1 in 121.54 s |
| Windows metadata + release tools | not measured separately | 9 + 65 in 32.33 s |

The Mac comparison saves 114.31 s (67.3%) per warm run. Rust alone did
not get faster on the Mac. Removing the parallel product specification
accounts for the saving. Do not extrapolate it to Windows, a cold build,
editor or browser tests, packaging, or end-to-end release elapsed time.

## Verification and limits

- macOS arm64 and Windows x64: local verification only. Each
  platform passed 9 metadata, 65 offline release-tool and 154 extension
  tests. An offline Linux x64 container ran the 498 accounting tests in
  82 test targets; the Mac driver validated that output with the Node
  results. This is not a hosted Linux producer.
- Each OS ran 1,471 script-disabled browser views: 35 screenshots, 252
  allowance, 18 economics, 122 identity, 162 speed, 720 breakdown, 90
  overlay and 72 hover across Chromium, Firefox and WebKit. Windows
  reported all 648 interaction observations with no deferrals. The Mac
  browser run took 255.55 s. Browser time is deliberately outside the
  developer-loop comparison above. The final full local preflight took
  281.79 s including focused checks and all 1,471 views. With unchanged
  inputs, the validated reuse path took 1.36 s.
- Each packaged collector: 12,000 initial rows, then 12,012 on append
  and 12,024 after restart, historical cache versions 5-7 and WAL checks.
  The six synthetic scenarios each platform ran produced 294 comparisons
  across 119 reports, 50 CSV pairs and 23,562 command links including
  calendar entries per platform. The latter vary by calendar. No mismatches.
- Mac VS Code 1.151.1 passed 21 native breakdown inputs and 9 speed inputs,
  including stale-command rejection. A prior test selected a date URI but
  could click a different bar via an empty label. Now the target itself is
  hit-tested. The verifier rejects a matching but wrong navigation sequence,
  including an incorrect day after a Yesterday transition.
- On the unlocked Windows desktop, VS Code 1.141.0 launched twice with
  isolated profiles. The interactive receipt showed trusted synthetic
  totals of 256,000, 291,000 and 326,000, advancing revisions and cleanup.
  The subsequent rebuild after moving a test module was checked separately:
  42 of 43 VSIX members were byte-identical. The 17,265,664-byte executable
  matched outside four PE timestamp fields and the CodeView GUID. The
  original collector was extracted again from the exact interactive VSIX
  and verified against its own runtime receipt. All six report scenarios
  passed there too, as did validation of both collector workload receipts.
  The interactive run was **not** repeated against the rebuilt VSIX.
  A future release must collect its own desktop proof on the exact artifact.

### Local fingerprints (SHA-256)

| Subject | VSIX | Agent |
| --- | --- | --- |
| Mac editor and packaged checks | `c5098e5a98aa5e64177a1daa2862039d60f50d061233376ccd017384bfb266e3` | `1582eb6f15fc02a7e3f0e6b1027e4900e73f95574b03a6e64737caf7ef89173e` |
| Windows interactive | `baf6a124bf27db1f18dbef74bbd6c849819fdcba8f0af31f1f33f47d319eb511` | `f1a57fa8729a1637a43d6c70e74bfc159f7764939a7482aead7ff2d8bdcc2d01` |
| Windows rebuilt package | `de1ed7c74cf22f48e177afa6de82db3a088733fa63cecb480df3b3e0a28a9b30` | `ccfa0d55e4177ed8b991fa89c45d526611cba7dabf24d159ec655d07f198d718` |

The 737 qualification inputs matched between the disposable and working
checkouts. The metadata and release-tool commands also passed after a fresh
locked dependency install without pytest or an injected Python import path.
The separate private companion, experimental source trees and independent
benchmarks are outside this product-suite retirement.

No publication, hosted CI, live data, live service handoff or OS registration.
Dedicated disposable runner checks in the release workflow remain mandatory.
These observations cannot substitute for source-bound release evidence.
