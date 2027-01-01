# Changelog

## Unreleased

## 3.2.1 - 2027-01-01

- Recover verified usage from large task histories that kept growing during
  capture, including compressed predecessors, mixed image records and
  very large compaction records.
- Resume eligible histories that went missing under an older collector,
  without changing retained usage or guessing at gaps.
- Show incomplete coverage beside totals and mark affected projects with
  **History pending**. Refresh coverage and allowance changes even when
  the ledger revision stays the same.
- Use the report's local calendar for allowance dates and capture times.
  Keep repeated and partial hours in order across clock changes.

## 3.2.0 - 2026-12-31

- Switch the overview between API cost and Tokens. See the headline, stacked
  root and subagent trend, heatmap and rankings update together, locally.
- Compare regular input, cached reads, reported writes and output costs
  overall, by project and by model. See the estimated cache read discount
  at each event's applicable API rates, not savings on a subscription.
- Rank projects and select named models by the active comparison metric,
  including projects outside the top 12 by tokens. Keep all accounting rows.
- Restore pointer access to comparison controls and Token Accounting. Mark
  unpriced usage and known subtotals instead of implying a zero cost.

## 3.1.5 - 2026-12-30

- Keep capturing on macOS when a reboot changes the disk number of the
  same local APFS volume. Start the updated collector once before rebooting
  so it can verify and remember the existing ledger.
- Continue to refuse a replaced ledger or missing evidence. If the disk
  number changed before this update, keep your data and seek recovery
  help instead of resetting it.

## 3.1.4 - 2026-12-25

- Resume historical Sound recovery between scheduled captures. Short,
  adaptive passes yield to new usage and resume after restart without
  starting extra quota probes. Manual Only stays manual.
- Skip blocks that cannot contain Sound receipts while preserving turn
  ownership checks, existing estimates and deduplication.

## 3.1.3 - 2026-12-24

- Track verified Sound generations and extensions separately from language
  and images. Show requested seconds, tool time and estimated Realtime
  output tokens, API-equivalent cost and Standard credits. Repeated lookups
  do not add clips or charges.
- Recover ImageGen receipts from verified compressed history. Retry stale
  image checkpoints in bounded capture passes without counting files as
  outputs.

## 3.1.2 - 2026-12-19

- Count completed images in parallel ImageGen calls individually. Ignore
  repeated completions and exclude failed attempts from output counts.
  Retry eligible older image gaps during bounded background recovery.
- Show estimated image tokens, API-equivalent cost and Standard credits when
  no token receipt is available. Keep these estimates separate from exact
  usage, language totals, Project Economics and plan allowance.

## 3.1.1 - 2026-12-19

- Restore output-speed samples when a long tool result crosses a capture
  boundary. Keep timing aligned with verified usage across restarts.
- Recover missing usage from supported compressed Codex history pages.
  Verify the opening counter and existing events before replacing a gap;
  keep the last verified totals when the evidence is incomplete.
- Record a short, local failure category and link the next capture to the
  failed attempt without storing raw errors in the diagnostic.

## 3.1.0 - 2026-12-18

- Keep the full Usage report in one view. Collect warnings at the bottom
  of Usage and Storage and put explanations next to their section headings.
- Use the calendar and theme controls in the dashboard. CSV export and
  project selection stay in the Command Palette. A saved project filter
  remains visible until you choose All Projects.
- Show weekly allowance, reset time and daily pace together. Expand the
  summary to inspect the full forecasts and allowance history.
- Refresh chart colors, labels and controls. Fold individual Project Economics
  rows and detailed usage readings by default, keeping the values available.

## 3.0.0 - 2026-12-18

- Replace the bundled Python collector with a native Rust executable on
  macOS Apple Silicon and Windows x64. Capture, ledger queries, reports,
  and CSV export run locally without a Python runtime.
- Keep the existing VS Code dashboard and saved usage history. Verify a
  backup before upgrading an existing ledger and prevent an older writer
  from silently changing the upgraded ledger.

## 2.14.0 - 2026-12-12

- Speed up Capture Usage and allowance history by avoiding duplicate reports
  and reusing verified accounting work. Keep the last verified view visible
  during a refresh when its scope still matches.
- Recover verifiable usage after a session history file is replaced, even
  when an earlier page is missing. Count each event once and flag gaps
  where the collector cannot verify the history.
- Keep model names readable in narrow breakdown tooltips by wrapping long
  values onto the next line.

## 2.13.10 - 2026-12-11

- Add GPT-6.3 Astra with launch-date Standard API-equivalent pricing, including
  long-context requests, and Standard Codex credit estimates.
- Distinguish Astra 6.3 from earlier models in usage and speed charts without
  changing existing model colors or markers.

## 2.13.9 - 2026-11-25

- Prevent a stale task reading from falsely splitting an allowance cycle and
  understating its API-equivalent value. Raw readings remain in history.

## 2.13.8 - 2026-11-21

- Keep verified later token usage when a continuation's opening history file is
  missing. Report the unknown opening separately and replace partial accounting
  without double-counting once the original boundary can be verified.

## 2.13.7 - 2026-11-17

- Add GPT-6.2 Astra and Sol with launch-date Standard API-equivalent prices,
  long-context API pricing and Standard Codex credit estimates.
- Give both models distinct, stable chart colors and point markers without
  changing existing model styles, capture or subscription allowance readings.

## 2.13.6 - 2026-10-29

- Keep each model's colors and point-marker shapes consistent across usage,
  cost and output-speed charts, legends, tooltips and compact overviews.
- Preserve model identities across filters, ordering and future releases, with
  fixed day/night colors and compatibility tests guarding the design contract.
- Keep project colors, neutral Other groups and separate account, small-sample
  and unknown/API-excluded cost indicators distinct. Refresh cached chart HTML
  without changing accounting, pricing, capture or retained history.

## 2.13.5 - 2026-10-29

- Load detailed allowance history on request so ordinary Usage refreshes keep
  current accounting, allowance estimates, pace and charts available sooner.
- Preserve requested history selections through theme, range and project
  changes, with explicit progress, errors and retry. Full history and CSV
  exports remain available; direct report API/CLI requests stay eager by default.
- Preserve canonical Auto transport, script-disabled command validation and
  separate validated cache formats for current-only and complete reports.
- Treat an explicit `CODEX_CLI_PATH` as authoritative, including when it fails,
  so an override cannot silently fall back to another installed account runtime.

## 2.13.4 - 2026-10-29

- Keep Usage accounting and issued navigation scopes reusable when selecting a
  display theme, including the first switch after loading Night.
- Keep the current report visible while the selected theme is prepared, with
  configuration and transport failures still shown explicitly.
- Preserve exact accounting, filter and chart/history selections, freshness
  invalidation, and the script-disabled dashboard security boundary.

## 2.13.3 - 2026-10-28

- Reuse immutable context and path metadata within project-filtered speed reads,
  avoiding repeated decoding without changing records, accounting or reports.
- Decode only speed records that could match selected projects, preserving
  aliases and all possible incoming project transitions before exact filtering.
- Preserve capture overlap, snapshot consistency and complete CSV exports.
  This narrow change does not address slow initial allowance preparation.

## 2.13.2 - 2026-10-28

- Bundle official unmodified SQLite 3.54.1 in both companion collectors.
- Add coalesced idle WAL progress and safely fenced physical reclamation,
  including retry after reader release and recovery across agent restart.
- Preserve source history, exact accounting, Terra pricing and the released
  report path. No 512 MiB derived-data limit or indexed backend is introduced.
- Keep SQLite locks intact while enforcing private file permissions.

## 2.13.1 - 2026-10-28

- Recognize exact GPT-6.1 Terra usage with effective-dated Standard API and
  Codex credit estimates, cache-write and full-request long-context arithmetic.
- Refresh retained valuations through the existing pricing identity. Earlier
  usage remains visibly unpriced; prior models, capture and storage are unchanged.

## 2.13.0 - 2026-10-22

- Retired Task Transfer, including its commands, CLI/API operations and private
  Codex registration layer. Existing chats, transfer files and saved folder
  settings remain untouched; Codex native handoff owns ongoing chat mobility.
- Reduced repeated dashboard aggregation, full allowance-history preparation,
  capture serialization and event-time pricing/turn work. Reuse preserves exact
  accounting, late corrections, history navigation and complete CSV exports.
- Shortened report write ownership and coordinated in-process SQLite writers to
  prevent the reproduced cold-report/manual-capture database-lock race.
- Added retirement/data-preservation coverage and removed only transfer-specific
  verification. The 3s Today / 5s first-30-day performance targets remain open;
  measured gains do not establish those targets or end-to-end VS Code latency.

## 2.12.5 - 2026-10-17

- Make output-speed tooltips easier to scan with readable local dates, labeled
  speed/range lines and a compact response/task sample note.
- Show speed-chart tooltips immediately on hover or keyboard focus, without the
  browser's native popup delay. Lead allowance tooltips with the remaining value
  and display capture times in the chart's local timezone.

## 2.12.4 - 2026-10-16

- Correct frozen collector worker startup so multi-file captures use the bounded
  process pool instead of silently recovering through serial parsing. Report
  infrastructure fallback counters consistently through capture results.
- Reuse project identity within a parse chunk, freshly validating every used
  identity before accepting it. Preserve checkpoint and attribution semantics.
- Require shipped-collector HTTP lifecycle, real overlapping workers, no-op and
  append proof with exact serial-oracle records for both platform packages.

## 2.12.3 - 2026-10-15

- Resolve paginated-task accounting from validated physical-rollout lineage,
  avoiding repeated inherited counters while preserving genuine new deltas and
  uncertain historical evidence. Bound recovery and fence incompatible writers.
- Compare models within a project by cost per response, cost per turn, responses
  per turn and tokens per turn, with compact values and measured populations.
- Show actual or bracketed reset periods, their API-equivalent usage, allowance
  used and estimated full-allowance value without changing monetary fits.
- Remove diagnostic-heavy chart disclosures and the ID-heavy Agents table;
  preserve Daily Summary, complete CSV export and explicit Copy Diagnostics.
- Accept canonical background-collector descriptors and keep long report/capture
  requests free from inherited socket idle timeouts.
- Qualify platform packages once and explicitly promote those exact bytes.
  Fail metadata early, isolate visual failures and verify original producer
  attempts when reusing healthy artifacts. Tag creation alone does not publish.

## 2.12.2 - 2026-10-13

- Reduce capture bookkeeping by querying only relevant repository-transition
  predecessors, sharing checkout discovery and indexing role validation.
- Prepare account chart reductions only for visible days, preserving exact
  historical readings, cross-day boundaries, conflicts and DST behavior.
- Reuse unchanged historical allowance fits across captures. Late usage, quota
  corrections, source replacements, pricing changes and lost tracking rebuild
  affected results safely; cache repair occurs before the next capture.
- Store historical report windows once instead of duplicating their readings
  in summaries. Keep pricing identity separate from the report storage format.
- Avoid exporting unused historical reading dictionaries for causal pace
  references. Preserve token totals, monetary values, account evidence and
  capture scheduling. Cold loads still prepare history; speed gains depend on
  the local workload and do not imply instant dashboard loading.

## 2.12.1 - 2026-10-11

- Speed up calendar-range changes by sharing account preparation, valuing
  historical intervals only when inspected, and reusing rendered chart sections.
- Avoid repeated economics aggregation and full pricing-table hashes per event.
  Key monetary caches by accounting rules rather than the package version.
- Show usage-bar tooltips immediately on hover or keyboard focus, with readable
  money, credit and token values instead of long floating-point decimals.
- Keep single-day hourly ticks compact, with timezone context shown once.
- Preserve exact accounting, retained account evidence, scope validation and
  snapshot checks; no capture, pricing-rate or source-event changes.

## 2.12.0 - 2026-10-10

- Add one Usage & Allowance Breakdown for the selected calendar range, with
  Daily/Hourly model or project stacks and project ranking. Compare tokens,
  API-equivalent cost and estimated Standard credits alongside account-wide
  captured weekly allowance or credit balance, including previous dates.
- Link each series to its own axis with compact keys and latest readings.
  Use slimmer centered bars, readable K/M/B values and subtle ticks for nonzero
  segments below chart resolution; keep exact values and continuity evidence.
- Distinguish observed-speed models with direct labels and unique markers;
  show middle-50% spread on hover or focus without dotted sample outlines.
- Clearly identify dedicated codex-auto-review approval checks as free for
  ChatGPT subscription use after the October 6 announcement. Preserve the
  existing zero estimated-credit rule, API-excluded tokens and earlier unknown
  pricing; ordinary code reviews are unchanged.
- Preserve source events, pricing, capture scheduling and monetary totals.
  Account overlays are not project billing attribution; no interpolation across
  resets or conflicts. Warm controls do not scan or reprice historical logs.

## 2.11.1 - 2026-10-08

- Fit observed-speed plots to their container with readable, collision-spaced
  date ticks and a permanently visible tok/s axis; remove horizontal scrolling.
- Keep Daily on the full selected range. Show Hourly's seven-day detail within
  a full-range daily overview, with explicit window counts and Latest week.
- Show account-wide historical timing recovery progress and a compact empty
  detail state without implying that the full selected range has no evidence.
- Preserve hourly observations across partial-hour DST changes by sharing
  observed-offset calendar buckets. Speed metrics, pricing and capture remain
  unchanged. The usage/allowance breakdown is a separate planned feature.

## 2.11.0 - 2026-10-08

- Add observed output-phase tok/s to Model Details and Daily/Hourly trends with
  median, middle 50% range, response/task counts, and visible small-sample gaps.
  Compare exact models across the selected range without splitting by effort;
  navigate hourly detail in seven-local-day windows without changing filters.
- Recover available historical timing in bounded, resumable batches shared
  fairly with image recovery. Preserve language, monetary, image and repository
  evidence through additive ledger/cache migrations and independent timing
  revisions; reports remain ledger-only with script-disabled chart controls.
- Reject ambiguous, conflicting, incomplete and tool-overlapping response
  evidence. Long generated content is structurally projected without retaining
  text; known large media rows resume safely without losing later responses.
- Add an explicit All Projects action that includes future projects. Keep a
  checked selection of all current projects as a fixed subset.
- Remove the redundant Usage reload icon while retaining Capture Usage,
  automatic refresh, Task Storage reload and Command Palette recovery.
- These client-observed workload samples are not pure server decode speed,
  end-to-end task throughput, or proof of a service rollout's causal gain.

## 2.10.5 - 2026-10-07

- Treat dedicated Auto-review usage after the October 6 announcement as zero
  estimated Standard credits for ChatGPT subscription accounting. Retain token
  counts, ownership and earlier unknown pricing; do not invent a public API rate.
- Exclude known included reviews from quota-cost uncertainty so they no longer
  block allowance calibration or calibrated pace. Rebuild derived costs and
  report caches without changing the live ledger's source events.
- Remove the redundant Share column from Project, Daily and Hourly usage
  details, matching Model Details. Comparison charts and Task Storage's
  numeric corpus share are unchanged.
- Add authenticated local structured-query support for the separate private
  companion experiment. No public ChatGPT plugin, tunnel or data sharing is
  enabled by installing this VS Code release.

## 2.10.4 - 2026-10-03

- Estimate Recent, Daily and Cycle average allowance pace from captured
  API-equivalent cost and a compatible current or previous allowance-value fit,
  including provisional fits, when the quota meter moves too little to measure.
- Use actual observed elapsed time for every period, including Daily's direct
  meter fallback. Switch all three periods together when a current fit is usable.
- Label cost-based rows estimated and retain method, reference, coverage and
  limiting reasons in existing folded diagnostics. Known zero priced cost is
  valid; missing or unpriced evidence falls back to direct measurement.
- Preserve reset and plan boundaries, live anchoring, full-meter cutoff,
  forecast expiry, monetary histories, credit accounting and capture scheduling.
  Warm HTML hits reuse compact state without historical fitting or cost scans.
- These workload-specific local estimates do not establish account-wide coverage
  or validated exhaustion accuracy; VS Code transport latency remains unvalidated.

## 2.10.3 - 2026-10-02

- Show captured credit balances beside the Plan Allowance heading without adding
  a standing line. Keep exact values on hover and net-change history in details.
- Fold existing caution text into diagnostics and label older balances last known;
  distinguish observed balances from estimated token credits and banked resets.
- Prevent usage after a full quota reading from inflating the included-allowance
  estimate while retaining raw history, ordinary costs, resets, and quota pace.
- Preserve existing data through a backup-protected schema-5 migration. Reuse the
  current quota probe and capture schedule; credit history starts with new captures.

## 2.10.2 - 2026-10-02

- Shorten quota pace rows to Recent, Daily and Cycle average, keeping each actual
  observed span. Show estimated exhaustion today, tomorrow or on its local date,
  with an approximate day/hour gap before reset instead of long hour totals.
- Keep full forecast dates and timezone offsets on hover and in accessible time
  metadata; refresh relative-day wording on report requests across local midnight.
- Preserve all pace calculations, evidence gates, expiry rules, dollar estimates
  and capture scheduling. Warm views still reuse the compact pace cache.

## 2.10.1 - 2026-10-02

- Add a third Cycle pace row using signed movement across the entire observed
  coherent quota window, including idle time. Show its actual multi-day span and
  compare it with the captured reset in the configured local timezone.
- Restart the baseline at actual observations after supported boundaries; never
  assume a zero-percent reset capture or a nominal seven-day cycle start.
- Reuse prepared continuity checkpoints and endpoint summaries without scanning
  the cycle during fitting. Keep Recent/Daily forecasts, dollar estimates,
  capture scheduling and compact warm-cache behavior unchanged. Exhaustion
  prediction accuracy remains unvalidated.

## 2.10.0 - 2026-10-01

- Add independent Recent and Daily conditional pace rows beneath each active
  Plan Allowance meter, showing actual observed coverage and the captured reset
  in the configured local timezone. Keep both when their outcomes disagree.
- Preserve signed corrections and exact live anchors; withhold unsupported
  forecasts and expire them after stale, failed, reset or predicted-exhaustion
  boundaries without moving predictions forward when opening a view.
- Reuse compact pace state on warm HTML hits and fit bounded observations from
  shared causal evidence preparation. New revisions still prepare history and
  uncached views still render it; sub-millisecond fitting is not an end-to-end
  VS Code latency promise.
- Keep dollar estimation, historical quota segmentation and capture scheduling
  unchanged. Exhaustion prediction accuracy remains unvalidated.

## 2.9.5 - 2026-09-30

- Label Plan Allowance observations as live probes, task snapshots, or recovered
  task snapshots so frequent task readings are not mistaken for collector polls.
- Show observation and reset details in local time, with source descriptions
  and original timestamp metadata on hover.
- Refresh cached details; capture frequency, allowance estimates, pricing,
  and reset detection are unchanged.

## 2.9.4 - 2026-09-29

- Fix false Previous window estimates caused by missing plan metadata within
  the current quota cycle; preserve real resets and provisional confidence.
- Refresh cached allowance calculations and report HTML after upgrading.

## 2.9.3 - 2026-09-29

- Restore Plan Allowance capture for system and user installs of the current
  ChatGPT-bundled Codex CLI on macOS.
- Show whether a quota meter is current, last known, or partially refreshed,
  with the successful observation's local date and time.

## 2.9.2 - 2026-09-29

- Recognize GPT-6.1 Sol with its published API-equivalent and Standard credit
  rates from launch; retain distinct GPT-6 Sol pricing and unpriced prelaunch
  history.
- Round Model Details estimated credits to two decimal places without changing
  ledger values or cost calculations.

## 2.9.1 - 2026-09-25

- Complete explicit legacy-service handoff when VS Code already owns the
  collector and the old service registration is inactive.
- Reject lookalike registrations, keep ambiguous macOS registrations for safe
  recovery, and confirm the selected home and successful capture.
- Keep ownership of the packaged collector when its running PID differs from
  the launcher PID.

## 2.9.0 - 2026-09-25

- Retire the separate native preview and its Open App command while retaining
  the Companion Usage, Task Storage, Task Transfer, export, and report UI.
- Add an explicit Command Palette handoff for previously registered Codex Usage
  background services; preserve the selected home and durable ledger.
- Keep capture scheduled while VS Code is open and disclose quota observation
  gaps while it is closed.
- Bundle the collector from an independent build location and validate each
  platform VSIX and extension-based visual captures before Marketplace release.

## 2.8.10 - 2026-09-25

- Expand Model Details in the shared dashboard with a keyboard-operable token
  and price breakdown for each model, and remove its redundant Share bar.
- Estimate GPT-6 Sol and Luna Standard Codex credits at published rates from
  2026-09-22; keep earlier and unknown activity visibly unpriced.
- Treat reported cache writes as part of ordinary input for Codex credits,
  without an additional cache-write surcharge.

## 2.8.9 - 2026-09-25

- Speed up repeated Plan Allowance report views by reusing indexed, account-wide cost calculations from the local ledger.
- Upgrade existing ledgers to schema 4 with a pre-migration backup while retaining source events.

## 2.8.8 - 2026-09-25

- Show remaining allowance in the native Plan Allowance meter with matching
  accessible semantics while keeping both used and remaining values visible.
- Default the shared Project Breakdown and Model Mix comparison to API cost;
  keep Tokens selectable across both charts.
- Hide Daily Cost Trend and Daily Details for Today and Yesterday presets only;
  custom ranges and the Hourly Heatmap remain available.

## 2.8.7 - 2026-09-25

- Verify the saved source head and processed boundary before continuing a
  trusted ledger generation, so device changes and reversions keep verified
  history while real replacements create distinct generations.

## 2.8.6 - 2026-09-25

- Avoid a duplicate generation-key collision when a source device identity
  returns. This release did not yet make content guards decisive for continuity;
  2.8.7 corrects that contract.

## 2.8.5 - 2026-09-24

- Render Plan Allowance usage as an accent-colored native meter across Chromium,
  WebKit, and Firefox, with explicit used/remaining values and keyboard focus.

## 2.8.4 - 2026-09-24

- Keep the 10-point allowance-fit threshold and show a dated previous estimate
  only when the newest window lacks a valid priced fit in the same series.
- Replace the two-point allowance sparkline with a compact, newest-first history
  of valid priced windows, including provisional and current observations.

## 2.8.3 - 2026-09-24

- Compact Plan Allowance bucket rows, format resets in the report timezone, and
  trim repeated headline context while preserving ambiguous series identity.

## 2.8.2 - 2026-09-23

- Focus Plan Allowance on the latest valid ongoing-window estimate, with
  earlier qualified estimates in collapsed details.

## 2.8.1 - 2026-09-22

- Recognize GPT-6 Sol and Luna in Model Mix and Project Breakdown, with stable
  colors and effective-dated API-equivalent pricing from September 22.
- Show unpriced coverage for earlier API usage and unpublished Codex credit rates.

## 2.8.0 - 2026-09-21

- Add account-wide Plan Allowance capture, bounded historical quota recovery,
  and confidence-gated observed API-equivalent allowance estimates.
- Read plan/rate-limit/usage metadata without starting a model turn; isolate
  probe failures and preserve content-free capture diagnostics.
- Preserve existing ledger and parser data through backup-protected migrations;
  report interactions remain ledger-only.
- Show active buckets, qualified completed-window trends, and nested reset-window
  and capture details in Day/Night layouts.

## 2.7.1 - 2026-09-12 - Fair Image Recovery

- Made bounded historical image recovery fair across large artifact-owning
  tasks and exposed complete, pending, unavailable, and artifact coverage in
  the Usage report instead of presenting incomplete empty history as no image
  activity.
- Kept the Agent Activity Daily Summary visible, collapsed the accessible
  per-agent table by default, and retained complete selected agent-day CSV
  export.

## 2.7.0 - 2026-09-12 - Image Generation Accounting

- Added accessible ledger-only Image Generation reporting with global, model,
  and expandable project views that remain separate from language accounting.
- Required the additive `image-generation-accounting` collector capability
  before loading the combined report, with an actionable update message for
  older collectors; report reloads, filters, and themes remain ledger-only.

## 2.6.0 - 2026-09-10 - Project Economics And Reported Cache Writes

- Added compact ledger-only Project Economics with weighted all-project
  benchmarks, project and model turn economics, coverage, medians, and
  small-sample labels.
- Kept economics on the extension collector's selected valued-record stream;
  range, project, and theme changes still reopen zero task JSONLs.
- Collapsed detailed Token Accounting and labeled cache writes as **Cache Write
  (reported)** to distinguish source ledger data from any inferred value.

## 2.5.0 - 2026-09-07 - Custom Ranges And Agent Activity

- Added inclusive local-calendar custom date ranges with sequential validated
  date inputs and range labels that stay readable in the Usage report.
- Added ledger-only Agent Activity and complete agent-by-day CSV export through
  VS Code's native save dialog, without exposing collector credentials to the
  webview or rescanning task files.

## 2.4.1 - 2026-09-06 - AWS Bedrock GPT-5.6 Pricing

- Added effective-dated Amazon Bedrock Standard In-Region API-equivalent rates for GPT-5.6 Sol, Terra, and Luna, including documented `us.` and `in.` inference-profile aliases.
- Preserved each historical Bedrock rate transition and excluded `global.` profiles because their pricing differs from In-Region usage.
- Advanced the report pricing revision so cached reports are revalued with the new Bedrock schedule.

## 2.4.0 - 2026-09-06 - Readable Long-Range Cost Trends

- Added one accessible **Week | Month** control to all-history Usage reports, defaulting to Monday-through-Sunday weeks and switching locally to calendar months without querying the ledger or reopening task files.
- Conserved the local-calendar daily cost and token series in both period views, including partial first and last periods, while retaining exact daily rows in the details table.
- Replaced clipped numeric-looking x-axis fragments with bounded readable temporal ticks and kept first/last tooltips inside desktop and narrow report viewports in Day and Night themes.

## 2.3.0 - 2026-09-05 - Shared Usage Comparison

- Replaced the Project Breakdown-only scale switch with one script-free **Compare by** control for Project Breakdown and Model Mix.
- Kept the interaction local to the rendered report by storing both token and API-cost widths in each bar, including explicit zero-cost widths for unpriced models.

## 2.2.0 - 2026-09-04 - Comparative Usage Charts

- Ordered model charts and details by GPT generation and product tier, and assigned stable, more distinguishable colors to current named models.
- Added Root task and Subagent API-equivalent dollar totals plus a Tokens/API cost scale switch to Project Breakdown.
- Made Model Mix use one shared chart grid so every neutral bar track has identical geometry.

## 2.1.1 - 2026-09-04 - GPT-6 Astra Pricing

- Added exact `gpt-6-astra` API-equivalent and standard Codex credit pricing from the first verified availability date, including cache-write and long-context API rates.
- Updated the GPT-5.6 Sol, Terra, and Luna standard credit schedules from the newly published rate table while preserving earlier usage at its historical rates.
- Kept plan-specific and Fast-mode multipliers out of estimates because local task records do not identify those billing contexts reliably.

## 2.1.0 - 2026-09-04 - Unified Dashboard UI

- Renamed the visible collection action to **Capture Usage** and replaced the ambiguous toolbar **Refresh** action with a view-specific reload icon, while preserving existing command IDs.
- Made Usage and Task Storage share explicit Day, Night, and Auto themes, one compact metric-strip treatment, and consistent headers, notices, tables, spacing, and responsive behavior.
- Added last-capture and source metadata to the toolbar, hid the Usage range outside Usage, and invalidated stale rendered HTML through a dedicated renderer revision.

## 2.0.1 - 2026-09-04 - Live Baseline Progress

- Refreshed an open Usage dashboard automatically when the collector advances the ledger or baseline coverage, replacing stale partial-baseline notices without requiring **Refresh**.
- Kept the 30-second automatic refresh quiet and ledger-only, and retained the last good dashboard if a background refresh fails.

## 2.0.0 - 2026-09-04 - Standalone Durable Ledger

- Rebuilt the extension as standalone macOS Apple Silicon and Windows x64 packages, each bundling its matching parent-bound local collector; the native app, Python, `uv`, and a source checkout are not required.
- Added collector setup, 15-minute default or custom scheduling, Manual Only, Capture Now, Codex-home selection, project-transition settings, and legacy-cache migration directly inside VS Code.
- Added persistent ledger-backed Usage, Task Storage, Task Transfer, project-transition review, and collector status through the authenticated loopback client.
- Kept scheduled capture alive while VS Code is open even when the dashboard is closed, with the optional unsigned native preview available only for capture that must continue outside VS Code.
- Split Marketplace packaging by platform and made publication depend on both VSIX jobs while native app builds remain separate unsigned CI previews.
- Removed the public Python CLI; the extension communicates only with the bundled or already-running authenticated collector.
- Added guarded onboarding migration for legacy schema-8 caches, including retained deleted-task history and an explicit source choice for genuinely divergent task records.

## 1.8.2 - 2026-08-29 - Release Gate Hardening

- Refactored internal cache result validation so native release-tag builds satisfy the focused-module guard on detached Git checkouts.
- Includes the multi-window cache coordination and archive-relocation recovery from 1.8.1 with no dashboard or workflow changes.

## 1.8.1 - 2026-08-29 - Cross-Process Cache Recovery

- Coordinated reports from separate VS Code windows through one shared cache lock instead of allowing duplicate append commits.
- Captured a fresh source inventory after any lock wait and rejected stale append checkpoints atomically before they can create duplicate rows.
- Kept reports working when Codex archives a task during direct fallback by finding and parsing the same task at its new path exactly once.

## 1.8.0 - 2026-08-27 - Codex-Owned Task Lifecycle

- Removed **Back Up Task** and **Prepare Task Rollover**, leaving **Analyze** as the only Task Storage row operation.
- Simplified the Task Storage protocol to schema 4 and removed backup- and rollover-readiness fields without changing inventory or amplification diagnostics.
- Documented manual **Fork in Codex** for continuity and a fresh task with a concise handoff for meaningful inherited-context reduction.
- Existing `.codex-task-backup` files remain untouched but can no longer be created, verified, or restored by Codex Usage.

## 1.7.8 - 2026-08-23 - Project Role Column Matrix

- Replaced repeated Root tasks and Subagents labels with one shared pair of comparison columns.
- Kept exact role totals and project shares visible while making smaller subagent differences easier to compare.
- Stacked the two labeled role cells cleanly on narrow dashboards and retained model colors and tooltips.

## 1.7.7 - 2026-08-22 - Sol Promotional Pricing

- Updated GPT-5.6 Sol API-equivalent estimates to the promotional rates announced for August 22, 2026.
- Kept earlier Sol usage on its original rates and applied the reduced rates to short- and long-context usage from the exact effective-date boundary.
- Kept Codex credit estimates unchanged because no new credit rate was announced.

## 1.7.6 - 2026-08-15 - Desktop Project Binding

- Added a guarded Desktop project-assignment preflight that blocks Import before file transfer when Desktop is running, the destination project is missing or ambiguous, or an assignment conflicts.
- Bound only certified, successfully registered tasks through an atomic global-state update with source rechecks, a sibling backup, post-write verification, and rollback.
- Kept VS Code-only imports on the supported app-server registration path and made unchanged re-imports repair missing Desktop assignments without rewriting task files or Codex SQLite.

## 1.7.5 - 2026-08-12 - Project Breakdown Layout

- Kept every Project Breakdown background track the same length across projects.
- Prevented Root tasks and Subagents headings from being cut off when a project or role has a small token share.
- Kept model tooltips inside the visible chart at both role boundaries.

## 1.7.4 - 2026-08-12 - Subagent Replay Accounting

- Corrected Usage reports that counted inherited parent-history replay inside newer structured subagent forks, which inflated totals and appeared under `unknown`.
- Kept the inherited cumulative history only as a token baseline, then attributed the subagent's actual work to the model recorded at its inter-agent boundary.
- Rebuilds the disposable parser cache once after upgrade; subsequent refreshes retain guarded append-aware performance.

## 1.7.3 - 2026-08-09 - Marketplace Product Guide

- Reframed the Marketplace README around installing and using the extension without cloning its source repository.
- Replaced repository-relative VSIX commands with Marketplace installation steps, removed development and CI internals, and rewrote cache behavior in user-facing terms.
- Clarified that Task Transfer requires the user's own destination project folder and added regression coverage to keep contributor instructions out of Marketplace copy.

## 1.7.2 - 2026-08-09 - Marketplace Workflow Guide

- Removed developer-specific corpus measurements from the Marketplace README and replaced them with a general explanation of storage amplification.
- Added a Quick Start, command-purpose table, and step-by-step Task Transfer, storage analysis, backup, and rollover workflows.
- Clarified recovery-ready versus salvage results, sensitive archive handling, and that the current extension verifies backups but cannot restore them.

## 1.7.1 - 2026-08-08 - Documentation Accuracy

- Clarified that corpus-size measurements are dated audit snapshots rather than expected installation sizes.
- Documented the complete native packaged release gates, including report/cache, Task Transfer, verified-backup, and storage-analysis smoke checks.
- Disclosed disposable SQLite caches and user-requested Task Transfer and verified-backup outputs in Marketplace privacy copy.

## 1.7.0 - 2026-08-08 - Storage Amplification And Rollover

- Added per-tree **Analyze** actions for repeated compacted-history bytes, inline-media markers, large descendants, and active-root history risk, with cancellable selected-tree progress and no model calls.
- Added conservative complete, partial, and not-analyzed states so the dashboard never presents missing evidence as a negative amplification result.
- Added **Prepare Rollover** for eligible recovery-ready trees. It creates a new verified backup, copies a text-only starter prompt, and provides a checklist without creating, archiving, restoring, or deleting Codex tasks.
- Upgraded the local disposable cache to schema 8 so ordinary usage parsing and explicit storage analysis reuse the same guarded append-aware evidence.

## 1.6.1 - 2026-08-07 - Guardian Approval Ownership

- Folded Codex guardian approval logs into their explicit owning task trees instead of listing them as `Root missing`, while retaining `codex-auto-review` under Subagents in Usage.
- Included guardian files in verified backups of their owning task and preserved genuine missing-parent and cycle diagnostics.
- Refreshed the storage ownership metadata once through bounded prefix reads without discarding or reparsing the schema 7 usage cache.
- Validated the corrected grouping on the live corpus: 409 false missing roots became zero and physical-byte accounting remained complete.

## 1.6.0 - 2026-08-07 - Focused Dashboard Views

- Split the dashboard into top-level **Usage** and **Task Storage** views, with Usage remaining the default and Task Storage retaining its full inventory and per-tree backup actions.
- Kept project and theme controls shared, hid the usage-only date control from Task Storage, and made view switching instant without regenerating the report.
- Remembered the selected view for the current extension session and reapplied it safely when an in-flight dashboard refresh publishes.
- Kept the webview script-free under strict CSP and added focused Usage and Task Storage Marketplace screenshots.

## 1.5.0 - 2026-08-07 - Verified Task Backups

- Added a **Back Up** action to each Task Storage row and the global **Codex Usage: Back Up Task** command, with project-first selection of exactly one task tree.
- Added strict `.codex-task-backup` format v1 using one-frame streaming PAX/zstd compression, canonical TAR termination, bounded session-index metadata, per-file and index hashes, whole-archive verification, and atomic verify-before-publish safety.
- Preserved structured descendants, active and archived copies, duplicates, and embedded side-chat content; transient metadata reads retry, while missing roots, relationship cycles, and unresolved corpus metadata produce warning-bearing salvage archives that are not recovery-ready.
- Added Maximum (zstd 19) and Balanced (zstd 9) presets plus the local-only, compressed-but-not-encrypted privacy disclosure. Backup does not restore, delete, or free storage.

## 1.4.0 - 2026-08-07 - Task Storage Insights

- Added a read-only Task Storage dashboard section and expanded `codex-usage storage snapshot` to show current local bytes by user-visible root task tree, separating root files from nested structured descendants and including active plus archived files.
- Added project-filtered, date-independent storage reporting with logical-byte totals, complete task-tree inventory, 1 GiB root and 10 GiB tree visibility badges, and disposable cache schema 7 rebuild behavior.
- Documented the release-validation corpus of 196.08 GiB across 2,525 files, including 187.63 GiB of structured descendants, as the reason task-tree visibility precedes future backup or restore workflows; 1.4.0 does not delete, back up, restore, or compress data.
- Counted side-chat bytes and token usage under Root task because local evidence stores them in the parent JSONL without a durable discriminator; the report discloses this rather than inventing a third role.

## 1.3.0 - 2026-08-07 - Guarded Append Performance

- Added disposable cache schema 6 with guarded active-file parser checkpoints, tail-only ordinary append refreshes, and atomic fallback to the prior complete generation.
- Shared one buffered byte-oriented parser across full and append work, skipped JSON decoding for large known-irrelevant payloads after a bounded 4 KiB classification, and scheduled eight-file groups by unread bytes.
- Made Task Transfer metadata discovery stop after valid `session_meta`, compiled effective-dated pricing indexes, and valued each usage record once per report.
- Added timing-sidecar and VS Code Output diagnostics for full parses, append parses, append fallbacks, and source bytes read.

## 1.2.0 - 2026-08-04 - Project Role And Model Insights

- Split each Project Breakdown row into user-visible root-task and structured-subagent groups, then stacked both groups by model with shared Model Mix colors.
- Kept exact model details while grouping chart models after the largest seven into visual-only Other, with complete accessible tooltips and project role totals.
- Added explicit usage-role persistence through disposable cache schema 5 and rebuilt prior local caches once without rescanning source files for each report view.
- Added a reproducible Playwright-generated Marketplace screenshot and release review gate.

## 1.1.0 - 2026-08-03 - Incremental Usage Cache

- Rebuilt the disposable schema 4 cache once after upgrade, then refreshed only changed complete files in one pass for usage and transition candidates.
- Kept candidate verification and SQLite in the parent process, refreshed transitions per task, and used range-aware UTC-microsecond cache queries with parent identity lookup.
- Serialized dashboard refreshes to the latest request and added the `Loaded in X.X seconds` toolbar value without promising a fixed load time.

## 1.0.0 - 2026-08-03 - Stable Marketplace Release

- Promoted the Windows x64 and macOS Apple Silicon Marketplace packages from Preview to stable `1.0.0` after both native packaged Task Transfer gates passed.
- Prevented multiline Project Breakdown and Model Mix tooltips from being clipped at the top edge of horizontally scrollable charts.

## 0.1.42 - 2026-07-31 - Faster Root-Task Transfer And Usage Refresh

- Listed only active user-visible root tasks in Task Transfer while keeping subagent usage in dashboard totals.
- Deferred complete task hashing and conflict planning until after selection by replacing browse-time usage parsing and all-task hashing with metadata-only inventory.
- Skipped JSON decoding for irrelevant Codex events without changing usage totals, pricing, cache schema, or aggregation behavior.
- Refreshed invalidated usage caches with at most four whole-file worker processes and parent-only eight-file atomic commits, retaining complete prior generations on failure without adding offsets, range pruning, or schema changes.

## 0.1.41 - 2026-07-30 - Reduced Terra And Luna API Pricing

- Applied OpenAI's reduced Standard API rates for GPT-5.6 Terra and Luna from July 31, 2026.
- Preserved historical estimates by retaining the original rates for earlier usage.
- Kept GPT-5.6 Sol API pricing and Terra, Luna, and Sol Codex credit rates unchanged.

## 0.1.40 - 2026-07-29 - Two-Stage Task Transfer Selection

- Split Import and Export into a project-only screen followed by a task-only screen.
- Started every task screen with zero selected tasks and removed projects from the selected count.
- Added Back navigation that clears task choices before returning to project selection.
- Limited task search to the chosen project while preserving cross-project Review Transfer Status.

## 0.1.39 - 2026-07-29 - Stable Windows Task Selection

- Fixed the Windows Task Transfer picker so VS Code's delayed selection refresh cannot undo task choices or make the selected count oscillate.

## 0.1.38 - 2026-07-23 - Deterministic Task Import Registration

- Made Import and Export one-project operations with all eligible tasks initially selected, while keeping Review Transfer Status cross-project and read-only.
- Added defensive one-project enforcement in the Task Transfer CLI and core.
- Registered certified imported tasks deterministically through an installed official Codex `app-server` using targeted reads.
- Kept certified imported files safe after registration failures and made a repeated Import retry registration.
- Documented cached-task-list refresh guidance and the no-model, no-direct-SQLite, and no-private-registry-write guarantees.

## 0.1.37 - 2026-07-21 - GPT-5.6 Cache-Write Accounting

- Preserved Codex cache-write token counts through parsing, local caching, aggregation, JSON, CSV, terminal, and HTML reports.
- Applied the published GPT-5.6 cache-write API rates, including long-context multipliers, while keeping Codex credits on their published input rate.
- Rebuilt available cached source data and disclosed the evidence limitation for retained records whose source JSONL is missing.

## 0.1.36 - 2026-07-16 - Task Transfer UX And Storage V3

- Repositioned the feature as deliberate Task Transfer with explicit Import Tasks, Export Tasks, and Review Transfer Status operations.
- Added a fresh, empty selection for every operation, persisted only the transfer-folder path, and removed saved task selections and project mappings.
- Kept persistent status usage-only while limiting transfer progress and failure text to active operations.
- Added extension-only destination project resolution through active VS Code workspaces and validated local folders without requiring desktop-app state.
- Added automatic migration to the version-3 `tasks/` transfer layout while retaining transfer files and local version-2 paired baselines.
- Added all-or-nothing directional preflight for Import and Export so a conflict, issue, or opposite-direction action blocks the selected batch.
- Aligned extension UI, Marketplace, README, and troubleshooting wording, and documented Windows x64 and macOS Apple Silicon as the current package targets; Linux packaging remains follow-up work.

## 0.1.35 - 2026-07-14 - Manual Cross-Platform Task Transfer

- Replaced Sync Now with separate Pull Tasks and Push Tasks commands.
- Removed automatic activation, focus, timer, and file-change sync triggers.
- Added safe canonical project matching and selective multi-record cwd rebinding for tasks pulled between Windows and macOS.
- Preserve remote task JSONLs while tracking intentional local/remote hash differences with paired baselines.
- Report tasks that still need the opposite direction after a successful manual transfer.

## 0.1.34 - 2026-07-14 - Exact Task Sync Selection

- Replaced project/conversation setup with one project-grouped task picker that stores exact selected task thread ids.
- Made project rows shortcuts for the tasks currently shown, so future tasks stay excluded until explicitly selected.
- Added remote-only task discovery so a task can be selected and pulled on another computer before it exists locally.
- Changed the selection schema to exact task thread ids; this invalidates previous project/conversation selectors, does not migrate them, and shows one-time **Setup required** after upgrading.
- Kept the version-2 remote layout unchanged, so no remote cleanup or republish is required. Version-1 folders still require a clean resync before use as version 2.
- Use task in user-facing sync copy while retaining thread id for the technical CLI and storage contract.
- macOS Apple Silicon packaged inventory/push/pull verified locally; Windows x64 is a CI-only release gate.
- Documented full-JSONL task sync as an option when built-in Codex handoff cannot complete for a very large task.

## 0.1.33 - 2026-07-14

- Store each synced conversation as one flat JSONL file and run each sync in one process for lower startup and scan overhead.
- Continue the same long-running Codex conversation on another computer when normal handoff cannot complete because the conversation is too large.
- Require an explicit clean resync when upgrading a version-1 sync folder to the version-2 layout.
- Preserve append-only prefix fast-forwards, transactional conflict detection, and conflict backup safety.

## 0.1.32 - 2026-07-09

- Added API-equivalent USD rates for GPT-5.6 Sol, Terra, and Luna from June 26, 2026, plus Codex credit estimates from July 9, 2026.
- Added GPT-5.6 request-level long-context API-only pricing for retained events over 272,000 input tokens: Sol $10/$1/$45, Terra $5/$0.50/$22.50, and Luna $2/$0.20/$9 per 1M uncached input, cached input, and output tokens. Codex credits remain flat.
- Mapped the official `gpt-5.6` alias to Sol while preserving partial-pricing warnings for unpublished variants.
- Documented that retained positive deltas are priced as request-level events, so cumulative session totals cannot trigger long-context pricing.
- Documented the local cache-write accounting limitation.

## 0.1.31 - 2026-07-03

- Added macOS Apple Silicon preview packaging with a bundled `codex-usage` executable.
- Kept Windows x64 packaging unchanged.

## 0.1.30 - 2026-06-24

- Hardened future-model pricing behavior so newly released Codex models show usage immediately while cost estimates stay partial until official rates are checked in.
- Refreshed the synthetic dashboard screenshot.

## 0.1.29 - 2026-06-15 - Marketplace Preview

- Prepared the extension package for Windows x64 Marketplace preview publishing.
- Added Marketplace support documentation.
- Kept Codex usage accounting local-only, with checked-in pricing and no telemetry.
- Documented that Codex fast mode is counted through recorded token usage but cannot currently be labeled separately because Codex does not write a per-turn fast-mode marker to session JSONL.

## 0.1.28 - 2026-06-12 - Compact Centered Heatmap

- Kept the hourly heatmap centered while restoring compact cell sizing so it no longer feels oversized.

## 0.1.27 - 2026-06-11 - Heatmap Legend Cleanup

- Removed the hourly heatmap legend line now that hover and keyboard-focus tooltips provide exact values.

## 0.1.26 - 2026-06-11 - Heatmap Palette Cleanup

- Removed the amber max bucket from the hourly heatmap so day and night modes use a calmer blue-only intensity scale.
