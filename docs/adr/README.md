# Architecture Decision Records

This folder records durable project decisions. Each ADR is short on purpose: enough context to remember why the decision exists, not a full project narrative.

Read the learning notebook in [../learning](../learning) for the story behind the system.

## Decisions

| ADR | Decision |
| --- | --- |
| [0001](0001-python-core-thin-vscode-wrapper.md) | Keep the Python core and use a thin VS Code TypeScript wrapper (partially superseded by ADR 0034). |
| [0002](0002-native-html-svg-dashboard.md) | Render the dashboard with native HTML, CSS, and inline SVG. |
| [0003](0003-effective-dated-pricing.md) | Price usage with effective-dated checked-in rate schedules. |
| [0004](0004-local-cache-for-performance-and-retention.md) | Use a local SQLite cache for speed and historical retention (partially superseded by ADR 0033). |
| [0005](0005-canonical-project-identity.md) | Group projects by canonical identity, not display label. |
| [0006](0006-bundled-windows-vsix-runtime.md) | Bundle a Windows x64 executable in the VSIX (superseded by ADR 0034). |
| [0007](0007-byo-folder-selected-conversation-sync.md) | Sync selected conversations through a bring-your-own local folder. |
| [0008](0008-three-way-prefix-aware-sync.md) | Use three-way prefix-aware sync to avoid unsafe overwrites. |
| [0009](0009-public-private-documentation-boundary.md) | Separate public docs, ADRs, learning notes, and implementation history. |
| [0010](0010-macos-apple-silicon-vsix-runtime.md) | Bundle a macOS Apple Silicon executable in the VSIX (superseded by ADR 0034). |
| [0011](0011-flat-single-process-sync.md) | Use flat conversation files and one plan-driven sync process. |
| [0012](0012-exact-task-sync-selection.md) | Select exact Codex tasks from one project-grouped local and remote inventory. |
| [0013](0013-manual-directional-cross-platform-sync.md) | Use explicit Pull and Push commands and rebind imported tasks to canonical local projects. |
| [0014](0014-manual-task-transfer.md) | Present the feature as optional Task Transfer with three deliberate operations: Import Tasks, Export Tasks, and Review Transfer Status. |
| [0015](0015-explicit-token-category-accounting.md) | Preserve explicit upstream token categories without reconstructing missing evidence. |
| [0016](0016-register-imported-tasks-through-codex.md) | Register imported tasks through Codex's supported app-server read-repair path. |
| [0017](0017-one-project-per-transfer-operation.md) | Constrain each Import and Export to one Codex project while keeping the transfer folder multi-project. |
| [0040](0040-range-aware-temporal-cost-chart.md) | Preserve exact daily details while presenting long all-history cost trends in readable calendar periods. |
| [0041](0041-custom-calendar-ranges-and-agent-activity.md) | Keep calendar ranges and Agent Activity ledger-only, bounded in the dashboard, and complete in host-saved CSV. |
| [0042](0042-project-economics-and-cache-write-telemetry.md) | Define ledger-only project-turn economics and present cache-write values as reported source telemetry. |
| [0043](0043-image-generation-accounting.md) | Keep image operations separate from language accounting and recover history through bounded, fair, artifact-first capture. |
The current Task Transfer inventory contract is recorded in [ADR 0018](0018-user-visible-task-transfer-inventory.md).
The bounded parallel cache refresh recovery contract is recorded in [ADR 0019](0019-bounded-parallel-cache-refresh.md).
The incremental range-aware usage-cache contract is recorded in [ADR 0020](0020-incremental-range-aware-usage-cache.md).
The explicit root-task/subagent usage-role contract is recorded in [ADR 0021](0021-explicit-usage-role-breakdown.md).
The guarded append-parser checkpoint contract is recorded in [ADR 0022](0022-guarded-append-parser-checkpoints.md).
The read-only Task Storage inventory contract is recorded in [ADR 0023](0023-task-storage-insights.md).
The superseded verified Task Storage backup contract is recorded in [ADR 0024](0024-verified-task-backups.md).
The separate Usage and Task Storage view contract is recorded in [ADR 0025](0025-separate-usage-and-storage-views.md).
The guardian approval ownership contract is recorded in [ADR 0026](0026-guardian-approval-ownership.md).
The storage amplification analysis and superseded rollover preparation contract is recorded in [ADR 0027](0027-storage-amplification-analysis-and-rollover.md).
The structured subagent replay accounting contract is recorded in [ADR 0028](0028-structured-subagent-replay-accounting.md).
The guarded Desktop project-binding contract is recorded in [ADR 0029](0029-guarded-desktop-project-binding.md).
The Project Breakdown role-column presentation contract is recorded in [ADR 0030](0030-project-role-column-matrix.md).
The Codex-owned task lifecycle contract is recorded in [ADR 0031](0031-codex-owned-task-lifecycle.md).
The cross-process cache refresh and rollout-relocation recovery contract is recorded in [ADR 0032](0032-cross-process-cache-refresh-recovery.md).
The persistent collector and durable usage-ledger contract is recorded in [ADR 0033](0033-persistent-collector-and-durable-ledger.md).
The Tauri native-app ownership and optional companion contract is recorded in [ADR 0034](0034-tauri-native-app-ownership.md).
The verified local project-continuity contract is recorded in [ADR 0035](0035-verified-local-project-continuity.md).
The standalone VS Code runtime and unsigned native-preview distribution contract is recorded in [ADR 0036](0036-standalone-extension-and-native-preview.md).
The unified dashboard interaction and theme contract is recorded in [ADR 0037](0037-unified-dashboard-interaction-and-theme.md).
The semantic model presentation and Project Breakdown cost-scale contract is recorded in [ADR 0038](0038-semantic-model-presentation-and-cost-scale.md).
The shared Usage comparison-scale contract is recorded in [ADR 0039](0039-shared-usage-comparison-scale.md).
The range-aware temporal cost-chart contract is recorded in [ADR 0040](0040-range-aware-temporal-cost-chart.md).
The custom calendar-range and ledger-only Agent Activity contract is recorded in [ADR 0041](0041-custom-calendar-ranges-and-agent-activity.md).
The project-turn economics and reported cache-write telemetry contract is recorded in [ADR 0042](0042-project-economics-and-cache-write-telemetry.md).
The independent image-generation accounting and bounded historical-recovery contract is recorded in [ADR 0043](0043-image-generation-accounting.md).

- [0044: Observed Plan Allowance Analytics](0044-plan-allowance-analytics.md), including period-first display evidence separate from monetary fits.
- [0045: Guard-Verified Ledger Generations](0045-guard-verified-ledger-generations.md)
- [0046: Model Category Valuations And Standard Credit Estimates](0046-model-category-valuations-and-standard-credits.md)

- [0047: Extension-Only Distribution](0047-extension-only-distribution.md)
- [0048: Transient Collector Launch Identity](0048-transient-collector-launch-identity.md)
- [0049: Credit Balances And Saturated Allowance Fits](0049-credit-balances-and-saturated-allowance-fits.md)
- [0050: Private Companion Integration Boundary](0050-private-companion-integration-boundary.md)
- [0051: Private Companion Structured Observations](0051-private-companion-structured-observations.md)
- [0052: Included Auto-review Accounting](0052-included-auto-review-accounting.md)
- [0053: Observed Output Speed](0053-observed-output-speed.md)
- [0054: Usage And Allowance Breakdown](0054-usage-allowance-breakdown.md)
- [0055: Range-Independent Breakdown Preparation](0055-range-independent-breakdown-preparation.md)
- [0056: Readable Script-Free Chart Inspection](0056-readable-script-free-chart-inspection.md)
- [0057: Presentation And Accounting Cache Identities](0057-presentation-and-accounting-cache-identities.md)
- [0058: Post-Capture Preparation Work](0058-post-capture-preparation-work.md)
- [0059: Lazy Account Display Partitions](0059-lazy-account-display-partitions.md)
- [0060: Historical Allowance Calculation Reuse](0060-historical-allowance-calculation-reuse.md)
- [0061: Qualified Artifact Promotion](0061-qualified-artifact-promotion.md)
- [0062: Native Observation Transport](0062-native-observation-transport.md)
- [0063: Real Input Observation Budget](0063-real-input-observation-budget.md)
- [0064: Paginated Session Accounting](0064-paginated-session-accounting.md)
- [0065: Retained Accounting Authority](0065-retained-accounting-authority.md)
- [0066: Accounting Capability Handshake](0066-accounting-capability-handshake.md)
- [0067: Bounded Accounting Upgrade Discovery](0067-bounded-accounting-upgrade-discovery.md)
- [0068: Ledger Writer Fencing](0068-ledger-writer-fencing.md)
- [0069: Missing Source Replay Authority](0069-missing-source-replay-authority.md)
- [0070: Candidate-Bound Latency Dispositions](0070-candidate-bound-latency-dispositions.md)
- [0071: Hosted Tooltip Observation Policy](0071-hosted-tooltip-observation-policy.md)
- [0072: In-Process SQLite Writer Admission](0072-in-process-sqlite-writer-admission.md)
- [0073: Snapshot-Pinned Dashboard Preparation](0073-snapshot-pinned-dashboard-preparation.md)
- [0074: Incremental History Preparation](0074-incremental-history-preparation.md)
- [0075: Compact Allowance Captures And Batch Valuation](0075-compact-allowance-captures-and-batch-valuation.md)
- [0076: Retire Task Transfer](0076-retire-task-transfer.md)
- [0077: Sound Receipts and Output Estimates](0077-sound-receipts.md)
- [0078: Private Rust Readers And Test Handoff](0078-private-rust-and-test-handoff.md)
- [0079: Managed Ledger Identity Across macOS Remounts](0079-macos-ledger-volume-identity.md)
- [0080: Metric-Aware Comparisons](0080-metric-aware-comparisons.md)
- [0081: Native Product Tests and Independent Release Evidence](0081-native-test-standard.md)
- [0082: Overview Measures and Cache Read Discount](0082-overview-measures.md)
