# Performance 3.0: Faster Use And Safer, Shorter Releases

2026-12-11 (Toronto) | Locally tested Dec 12. Not a release or version bump.

Open Today, see what just changed, inspect the details and ship a fix without
long waits, even with a large accumulated ledger. The numbers, warnings,
controls and evidence for a release must remain as trustworthy as before.
The result spans the collector, VS Code, the separate private web service
and the path from a candidate to two verified Marketplace downloads.

## Direction And Ownership

The owner agreed to a production baseline, release acceleration first, then
responsive dashboards, incremental accounting and an evidence-based architecture
decision. Deliver independently useful improvements. Do not launch a rewrite.
The technical defaults, adoption tests and estimates below are proposals for
execution. They are not permission to start or an assertion that targets are met.

- Work from the retained production repository containing the
  [2.13.10 receipt](../release/2026-12-11-2.13.10-published.md), at planning
  main `477841b`, source tag `v2.13.10` = `30c7015`. Verify refs, status,
  installed versions and drift; pin the actual deployed control for each
  comparison. Keep a cumulative comparison to 2.13.10. Never reset, rebase or
  merge the separate paused October checkout. Preserve its uncommitted work,
  branches, backups and failed experiments. Its native index is not shipped.
- Maintain this one plan and link evidence from it. The
  [earlier roadmap](report-performance-slices.md), [history release](on-demand-allowance-history.md)
  and [post-capture investigation](post-capture-dashboard.md) are closed.
  They are sources of fixtures, failure cases and decisions, not active grants.
  Private service code, paths, fixture identities, raw traces and screenshots
  stay outside public Git and CI. Use synthetic cases in shared tests.
- Prefer removing repeated work on the shipped path. A cosmetic loading screen
  alone leaves the delay; a new read model up front risks paying more to build
  and maintain it than it saves. Use small end-to-end comparisons to choose.
  No reduced precision, retention cuts, changed pricing, shorter history,
  changes to collector or fleet schedules, public web access or product scripts.

## Scorecard

Use elapsed wall time on the named path, including queueing on that path.
Track these **stretch targets** separately from incremental adoption. A miss
stays visible. Completion requires material measured gains in accounting
work, complete everyday journeys on both surfaces and the full release path.
Report each independently, including any remaining distance to the targets.

| Journey | Prior evidence, not a current baseline | Target |
| --- | --- | --- |
| VS Code Capture Usage click to complete fresh Today visible | 11.760 s, source-backed native median; separate packaged observation 7.816 s | <2 s |
| First Today with empty derived caches, request to complete report | 9.304 s, prior source first load; recheck cache state | <1 s |
| First explicit allowance history click to usable requested details | 8.606 s, native median | <2 s |
| Identical warm report, request to complete response | roughly 75-100 ms backend | <100 ms |
| Full qualification dispatch to valid frozen and native proof | 2.13.10 first attempt failed after ~21 min; ~29 min with recovery | <8 min |
| Qualification dispatch to both verified public downloads | 2.13.10 ~40 min including recovery, excluding earlier local work | <15 min |

Measure backend, native and web times separately, never substitute one for
another. For both UIs aim for <1 s to **fresh useful** Today and <2 s to
**complete** Today on ordinary refresh with saved data. Distinguish from
capture-inclusive timing above. For web, separately measure pull click to
verified new generation, and navigation during a pull. No WAN claim from a
loopback result. UI and backend targets refer to matched medians.

**Full release win:** require a shorter comparable wall from the first
release preparation of frozen source through both independent public hash
checks. Include local setup, build, verification, preflight, handoffs, queues,
misses, retries, operator time and propagation. Show cold and reused work
separately, including the cost of producing reusable inputs. Establish the
control from retained records plus matched local preparation where possible;
mark unknown intervals, never zero them. Without a comparable observed full
path and an authorized real publication, credit only proven phase savings.

A slice earns adoption through a material matched improvement in its declared
primary path plus all applicable safeguards below. Before changing code, record
the bottleneck, primary journey, comparison and threshold. Proposed defaults:

- For a slow dashboard journey, at least 2 s median paired saving to **complete**
  or reaching its absolute target with a clear measured saving. For progressive
  delivery, the same saving to fresh useful content or reaching that target
  with a clear saving can earn an intermediate release only if completion and
  subsequent work do not regress. This is not the complete-report win.
- For release engineering, demonstrate at least 5 min shorter **successful**
  qualification wall or the <8 min goal with a clear saving. A specific
  reliability fix may ship on reproduced failure and repaired proof alone; do
  not count avoiding an unlucky rerun as a build speedup. Judge later bottlenecks
  by their own contribution to the remaining end-to-end gap.
- For each surface and ordinary control journey reject a median regression
  exceeding both 10% and 100 ms, or peak process-tree RSS growth exceeding
  both 10% and 32 MiB. Inspect tails, responsiveness, CPU, idle work, runner
  minutes, storage and write contention independently. Explain noisy results
  with new matched evidence, not selected retries. Do not move waits into
  startup, capture, export, background work, later clicks or another platform.

## 1. Establish The Control

1. Collect versions/digests, host, runtime, measurement boundaries, workload
   counts, clock/timezone, cache state and failure handling before timing.
   Verify the official package hashes. Inventory the private **deployed** build,
   overlay, worker and assets read-only. The older staging tree differs in
   `review.cjs`, `review_worker.py`, `report-host.js`, `review-allowance.cjs`
   and `fleet.cjs`. Start a private disposable staging copy from verified
   deployed code, not an overwrite or a deployment of that older tree.
2. After the scoped data grant, use SQLite online backup from read-only
   sources including committed WAL, or a sealed existing consistent backup.
   Record coverage, event/project/turn/quota/timing/image counts, selected
   ranges and hashes. Never copy just MAIN from an active WAL database.
   Use an owned growing synthetic source and quota fixture to drive **ordinary**
   changes. Also use complete synthetic, missing-history, correction, high-volume
   and scaled-history controls. Disclose what an offline partial copy cannot
   exercise. No raw session discovery, live account calls or remote collection.
3. Reuse `scripts/collector_smoke_environment.py`, `profile_dashboard.py`,
   `benchmark_capture_load.py`, `allowance_native_journey.py` and the packaged
   observer pattern in the post-capture investigation where applicable.
   Override the old v2.12.1 comparison default. The bookkeeping tool can read
   repository paths and local state; isolate those too. The profiler defaults
   to priming allowance: select modes explicitly and verify all derived caches
   on the copy, not just those cleared by `--account-mode empty`. Check
   containment before native launch: disposable homes, profiles, ports, workers
   and descriptors, CLI sentinel or owned fake, original-file/discovery guards,
   no fallback to installed collector, login or network. Use a loopback fixture
   for web with recorded/synthetic transfers, isolated state and no real SSH.
   Check free space before staging; reuse sealed inputs, prune only owned
   scratch after verification, keep compact private evidence and failure logs.
4. Trace one action across each boundary with a correlation ID and monotonic
   intervals, not by subtracting unrelated clocks. Separate discovery, append,
   parse, ledger commit, writer waits, allowance, valuation, economics, speed,
   breakdown, HTML, payload bytes, transport, paint and usable actions.
   For web split queue, backup/import/verification, worker startup, scoped
   report, shared panel, compression and frame paint. For releases reconstruct
   the dependency path from every attempt's original job/step timestamps and
   coordinator phases; count reused origins once. Profile separately from
   uninstrumented adoption runs. Neither nested times nor parallel jobs add.
5. Record a short whole-path screen on each control. Validate observer cost
   and content with known values and a changed generation. Include cold start,
   warm repeat, Today/30 days/all history, busy project/custom filters, theme,
   history first/page, CSV, no-op/usage/quota/both updates, automatic refresh
   and a deliberate fault. Rank avoidable time and work; use existing tests
   and observations before adding instrumentation. Keep a concise table of
   control, candidate, delta, sample count, scope, exclusions and next decision.
   No gain claim yet.

**Direction review:** require the relevant control before choosing each change,
not all controls before starting the first. Start with the highest-impact
authorized release change supported by measurements. Private access need not
block release work. Complete each remaining baseline for its own comparison;
label synthetic-only limitations. If timing or isolation is unsound, fix the observer
before optimizing. A disproved idea is useful evidence, not delivered speed.

## 2. Accelerate Qualification And Publication

### Shorten The Critical Path

- Read `.github/workflows/package-vsix.yml`, `scripts/release/process_timings.py`,
  `process_coordinator.py`, `policy.py` and the
  [promotion runbook](../release/qualified-promotion.md). The last run spent
  16m12s in Linux runtime preparation and 4m43s in Python tests. macOS packaging
  took 13m06s in parallel. Inspect its breakdown before attributing all of it
  to compilation. Five visual suites already share three slots. Even a free
  runtime leaves a long visual path (~4m49s for one job), metadata, hosted
  freeze (~30s) and native replay (~2m47s). Recompute the limiting path after
  each improvement, including queueing and runner cost.
- Leading hypothesis, not a prerequisite: reuse the **dependency runtime**,
  not a cached candidate. Choose by measured impact and available authority.
  Cover Linux core and the macOS package builder where material. Start from
  `scripts/build_sqlite_runtime.py`, `runtime_sources.py`,
  `macos-package-runtime.sh` and `check_sqlite_runtime.py`. Key by platform,
  architecture, runner image/toolchain, pinned source digests, flags, builder
  closure, ABI and canonical install prefix. The build embeds absolute paths.
  Prove clean-runner restore and linkage; prefer a stable prefix to rewriting
  binaries. Keep Windows on its native build unless its own data warrants work.
- Use a trusted clean build as producer, immutable identity and an independently
  trusted digest or verified producer attestation bound to that exact input set.
  Verify before extraction/execution with trusted bootstrap tools, validate
  archive paths/links, full tree including executable bits and absence of extra
  code, then runtime, SSL, SQLite and locked dependency checks. A key hit or
  a manifest inside the same archive is not authority. No untrusted producer
  or broad restore keys. Miss, expiry, drift or invalid bytes: discard, rebuild
  clean in isolation and record why; never qualify a suspect runtime. Prove
  tampering, cross-platform, stale, path and clean fallback cases. Compare
  cold build plus reuse over actual candidate frequency, not a free preload.
- Where measurements justify it, balance independent tests inside the
  existing gates, then consider separate jobs only if runner availability
  justifies the overhead. Keep isolated environments, serial-only cases,
  browser order, full raw inventories and exact union with no missing,
  duplicated, new skipped or silently deselected cases. Preserve mandatory
  visual, latency, archive, handoff, packaged collector and native assertions.
  If job graph or receipt inputs change, update producer, verifier, contract
  fingerprints and negative tests together. Never overlap by giving native
  replay different bytes or accepting unverified hosted inputs.

### Remove Recovery And Coordination Delays

- Reproduce the Windows packaged WAL timeout with controlled readers and
  quiescence. Compare `scripts/packaged_wal_smoke.py` status polling against
  passive observation; inspect `agent_storage_maintenance.py`, `sqlite_activity.py`
  and `sqlite_wal.py`. Checkpointed frames and deferred reclamation do not
  establish cause. Fix the proven observer or product owner. Preserve deadline,
  actual zero WAL, integrity, original data and active-reader safety. Repeat
  under contention and on Windows. No timeout inflation or automatic retries.
- Measure local preflight selection/reuse and handoffs, the two independent
  inspections, dry-run, promotion and catalog propagation separately. The
  last promotion spent 26 s checking history and 52/53 s recording intents;
  investigate repeated immutable Git object reads in `scripts/release/git_journal.py`.
  Reuse only verified immutable inputs; always revalidate live heads, ancestry,
  complete history, proofs and anchored intent before upload. Do not parallelize
  conflicting journal writes or remove independent public-byte checks.
- Exercise workflow/qualified-artifact, process coordinator, publication
  history, runtime and WAL tests, plus missing/shuffled cases, copied attempts,
  tampered bytes, interrupted dispatch, conflicting history, partial uploads
  and safe resume. Follow [ADR 0061](../adr/0061-qualified-artifact-promotion.md).
  In authorized nonpublishing runs compare matched successful control and
  candidate; exercise affected failure/retry paths and credential-free dry-run.
  For runtime reuse changes include a clean miss and independently restored
  hit, then repeat the hit on a fresh runner.
  Keep all failures, eligibility waits, total runner time and local preparation.
  Measure actual publication only on the next requested release. A dry-run,
  forecast or fast single job cannot establish the <15 min claim.

## 3. Get Fresh Answers On Screen

1. Trace `extensions/vscode/src/extension.ts` (open, capture, status and
   refresh serial), `agentClient.ts`, `dashboardNavigation.ts`, `reportHtml.ts`
   and `src/codex_usage/{breakdown_reports,speed_reports,agent_reports}.py`.
   The base may prepare allowance before its HTML lookup. Existing deferred
   history, theme and memo paths are controls, not new optimizations.
2. First keep a **same-scope** last verified view visible with an explicit
   timestamp and refreshing/error state. Never show it under another filter,
   account, home, range/day or machine. Disable obsolete commands, keep retry
   and the last verified timestamp on failure. With no eligible view, show a
   neutral loading state. Old data, a spinner or an empty panel never stops
   a fresh-result clock.
3. Probe an opt-in summary followed automatically by complete content. Prefer
   avoiding work to sending the entire document twice. A fresh useful view
   includes current selection, tokens, API cost, credits, cache/exclusion
   data, coverage/gaps, machine freshness and applicable account balance,
   meters, reset and current estimates with their true status. Include pricing
   and freshness caveats. No provisional zeros or missing warnings.
   Complete means all previously automatic tables, economics, images, charts,
   models, speed and controls are rendered and usable, including the history
   invitation. Preserve explicit history load, paging, intent and full CSV.
4. Keep the default eager API/CLI and compatibility path. Bind staged parts to
   one pinned evidence identity including presentation clock rules, scope and
   request serial. Do not hold SQLite leases while waiting for UI input.
   Reject mixed or superseded replies, including changes during assembly;
   coalesce redundant requests, ensure progress under continuing capture and
   surface newer evidence. Test user input between paints, focus, scroll,
   stale actions, cancellation, hidden panels, retries and old collectors.
   Keep native scripts disabled, CSP and command allowlists. Prefer a bounded
   host-driven replacement to DOM scripting. Measure bytes, paints and time
   until the **next interaction** works. Retain one-pass delivery if better.
5. In private staging measure the serial queue in `review.cjs`, per-query
   Python startup, `report-host.js`, `review_worker.py` and the extra shared
   allowance query in `review-allowance.cjs`. First test avoiding redundant
   scoped allowance preparation or reusing verified panel results. Check cold,
   compressed and unchanged responses. Introduce concurrency only with bounded
   workers, pinned generation lifetimes, session isolation and verified cleanup.
   Measure interactive requests during sync, not just a pre-rendered snapshot.
6. Keep the three individual views and combined view. Bind selected usage and
   combined allowance to their **separate** verified generations, displayed
   timestamps and freshness. Preserve private grouping, range controls, hashed
   identities, import checks, overlap refusal, last-good and unavailable states.
   Never replace combined allowance with local-only data. Test remote loss,
   partial success, expiry, stale combined data, rapid switching and private
   service recovery. Preserve authenticated routing, no-store, frame isolation,
   script-blocking CSP, startup/manual pulls and 15-minute saved-capture sync.
   Do not start a collector from a report.

## 4. Make Repeat Work Follow The Change

- Start with a measured expensive path through `agent_capture`, `ledger_sync`,
  `ledger_materialization`, `allowance_index`, `allowance_queries`,
  `speed_queries` or `breakdown_preparation`. Count rows touched and bytes
  read/written before choosing the smallest dependency boundary. Treat capture
  itself as a target when parsing, discovery or commit dominates. Keep
  incremental parser guards, missing-page recovery and writer admission.
- Reuse existing `dashboard_preparation_tracking`, `history_quota_journal` and
  `history_preparation_cache` where their guarantees apply. Separate usage,
  quota/provenance, timing, pricing and presentation dependencies. Prove a
  dependency is irrelevant before omitting it. A quota-only change need not
  revalue unchanged usage; usage can still change account-wide period values.
  A clock change can move date, freshness or forecast without a new revision.
- Prototype one exact hour/day/project/model partition or ordered checkpoint,
  not a second ledger. Integer buckets can combine when membership is proven.
  Preserve event-time API and credit schedules, aliases, context tiers, ordered
  floating arithmetic, population membership, turn order, unique counts and
  exact medians. Do not sum rounded subtotals, take medians of medians or
  equate a task with an event. Replay ordered events or rebuild if necessary.
- Invalidate both old and new membership, dependent windows, neighbors and
  suffixes for corrections, project lineage/role changes, backfill, deletion,
  same-time events, reset/plan changes and repricing. Unknown lineage,
  journal loss, older writers, replacement, corruption or epoch mismatch
  require safe recomputation. Stage outside writer ownership, publish atomically
  only if revision and source dependencies still match. Bound derived storage,
  retain no extra raw logs, test eviction, interruption, rollback and repair.
- Demonstrate locality with fixed-size appends on at least two growing history
  sizes, same output scope and controlled changed windows. Show untouched
  historical partitions are not reread/repriced/rebuilt in the optimized
  ordinary path. Record legitimate dependencies and full fallbacks. Include
  no-op, restart, correction then replay, and backfill twice with exact parity.
  Measure update plus display, history, export and the next update together.

## 5. Decide Whether A Different Engine Is Worth It

Review after the first packaged and web comparisons, and earlier if a design
moves cost into capture, needs new authority, cannot preserve ordered results
or cannot plausibly close a material gap. Use normal Relay direction review
during execution, not another human approval stage. Prefer stopping at the
simpler shipped architecture when it meets the need.

Only with a measured residual bottleneck compare an isolated SQL, native or
other alternative against the best improved path. Past construction overhead
is a warning, not a measurement of the paused native design. No automatic
revival of that work. Measure cold build, hashing, install, publication,
interleaved capture and real update/display/export cycles on both arms.
Default to ten cycles for continuity, or predeclare another matched horizon
justified by observed use and rebuild frequency. Report break-even, including
setup and maintenance. A slower build must be explicitly initiated, with
progress, cancel and resume. Keep the existing verified path usable before
and during it. Test first launch after upgrade, Today, refresh and capture
with no build, in progress and after cancellation. No blocking startup,
hidden rebuilds on ordinary updates or exclusion of upgrade waits.
Require material everyday benefit over representative use, exact results, bounded disk,
aligned process-tree memory, safe fallback and portability to both package
targets. Measure added capture delay (aim <=100 ms, reject >250 ms under
matched contention). A losing probe closes that option; record unmet user
goals and next choices. A new runtime, ownership migration or larger rewrite
needs a separate decision, not speculative production implementation.

## Evidence, Delivery And Recovery

- Use the representative large-ledger control for the primary comparisons,
  including busy selected ranges, actual per-machine and combined snapshot
  sizes for web, and ordinary growth for capture. Missing representative
  coverage means fixture-only evidence, not a production-scale speed claim.
  For each material UI claim use an excluded setup pair then ten alternating
  independent matched pairs for the affected primary journeys. Same hardware,
  host, selection, workload, runtime policy and declared cache state. Use normal
  product clocks and equivalent freshness/reset conditions, never change the
  host clock. Use fixed clocks separately for exact comparisons. Save raw
  samples, paired differences, medians, range, worst stalls, misses and failures.
  Instrumented runs and direct SQL appends are attribution only. Reuse valid
  evidence; repeat affected comparisons after fixes. Do not attach a long UI
  campaign to every CI run.
- Native proof uses the actual control and candidate VSIX, bundled collectors,
  normal HTTP capture and disposable VS Code profile, unchanged shipped assets
  except declared acceptance activation metadata. Observe painted values,
  chart and working actions, not server completion. Bind to package/runtime
  hashes and reconcile with qualified bytes; refresh affected proof on drift.
  Web proof uses the actual staged host, workers, panel and rendered frame
  with a real browser including WebKit. Verify the deployed route separately
  after authorized rollout. State Windows native UI and network coverage limits.
- Compare against a frozen independent control: all fields, component amounts,
  chart data, table ordering, histories, speed eligibility, CSV bytes and
  filenames, valid action transitions and errors. Normalize only documented
  timing/version, dynamic IDs with equivalent binding and intended UI changes.
  Cover partial and complete evidence, missing opening history with later root
  usage and idempotent backfill, replicas, repeated DST hours, midnight, clock
  rollback, cross-period resets, stale reads, mixed prices and concurrent writes.
- Extend affected tests such as `test_dashboard_work_contract`,
  `test_paginated_opening_gap`, `test_parallel_report_equivalence`,
  `test_history_dependency_invalidation`, `test_allowance_on_demand*`,
  `test_frozen_monetary_parity`, extension refresh/navigation and private
  fleet/report/panel suites. Run the existing locked verification suites and
  independent scoped review. Measure aligned parent/child CPU and RSS,
  logical/physical DB, WAL and scratch high-water, settled growth, writer
  admission/hold and payload size. Set measured storage budgets before adoption;
  no unbounded cache, leaked process or growing idle backlog.
- Deliver independently reversible changes. Keep old readers and verified
  full recomputation available; roll back optimization or discard only owned
  derived state on a defect. Re-run the actual failed journey after repair.
  In private staging exercise failed refresh, restore and next successful pull.
  Before authorized activation preserve known-good service bytes/config/state,
  switch atomically, verify the authenticated route, freshness, all views and
  scheduled sync; restore and verify the prior build if unhealthy.
- For a requested Marketplace release qualify the exact committed source,
  verify both packages, normal gates and dry-run, promote only matching tagged
  bytes with retained per-target intents, then independently verify both
  official hashes and receipt. Never re-upload on uncertainty; reconcile
  existing runs and journal, wait for catalog visibility, fix published
  defects with a new version. Report separately what is measured, locally
  verified, qualified, published and deployed. Keep missed targets open.

## Handoff And Forecast

The owner subsequently requested autonomous execution of all five phases
through Relay Direct, including separate tasks and model/effort selection.
No deadline. Use judgment within scope and record consequential decisions
only. The original permission checklist follows for clarity.

- Local execution: request the implementation scope, isolated tools/builds
  and native tests, read-only ledger/saved-snapshot backup and private service
  staging as needed. Synthetic work can proceed under local scope without
  private access. Never read original conversations or credentials for trials.
- Ask for any needed source pushes, standalone hosted experiments or new
  producer infrastructure outside a requested publication, and separately
  scoped live private deployment/restart and recovery. Existing standing
  Actions approval covers Marketplace publication workflows for a requested
  release, not an instruction to publish Performance 3.0 now. Do not re-ask
  for covered Actions. No installation into the user's editor, live ledger
  edits or remote collector changes. Native confirmations still apply.
- Within scope the director chooses instrumentation, implementation details,
  isolated parallel checks, ordinary fixes, retests and cleanup; proceed after
  internal checks. Keep overlapping writes serial. Prefer cohesive modules
  around 400 lines; review before expanding large files and explain substantial
  edits that leave files over 500 lines. Avoid unrelated refactors. Stop only the
  affected path on missing authority, unsafe isolation, unexpected data loss
  risk or incompatible evidence. Carry on with independent authorized work.

Estimated hands-on engineering, including review, repairs and verification:
control 3-6 h; release work 8-18 h; both dashboards 10-22 h; incremental
accounting 12-30 h; architecture decision, integration, activation checks and
cleanup 4-10 h. **37-86 h total**, assuming existing harnesses and one bounded
engine comparison, not a rewrite. Allow roughly 1-3 h additional external wait
for hosted comparisons and 0.5-1.5 h per requested release, plus variable
queue/catalog and approval delays. Re-estimate after the control and first
end-to-end win; estimates are not timeouts or retry budgets.

## Planning Reviews

Two independent read-only reviews requested GPT-6.2 Sol with explicit
settings (not independently attested). Outcome review (Xhigh) required
representative large-ledger comparisons and a local-preparation-to-public
release clock. Execution review (Medium) removed cross-surface prerequisites,
fixed sequencing and unrelated cache trials, and allowed a justified workload
horizon. The focused outcome recheck added explicit, nonblocking bootstrap
and first-upgrade checks. These are planning decisions, not performance proof.

## Execution Decisions

- Work locally from the retained production checkout and read-only copies
  under the E2E request. Separate release, native/accounting and private web
  owners; keep private staging, disposable inputs and evidence in ignored
  output only. No overlapping edits. Coordinate timed adoption runs and
  integrate after checking each result. No resurrection of October work.
- Distinguish locally proven changes from hosted qualification, actual
  Marketplace publication and private activation. Preserve the publication
  and live-environment boundaries above. Do not block independent work on
  a pending external action.

## Local Results (2026-12-12)

Controls: verified 2.13.10 and deployed web build. Ten alternating pairs
per profile after excluded setup; no scored exclusions. UI times include
rendering. Savings are paired medians, not subtracted medians. Units: seconds.

| Journey | Control median | Candidate median | Median paired saving | Faster / 10 |
| --- | ---: | ---: | ---: | ---: |
| VS Code open | 16.23 | 14.08 | 1.77 | 9 |
| Capture to fresh useful and complete Today | 27.20 | 7.53 | 19.80 | 9 |
| First allowance history | 16.99 | 8.87 | 7.88 | 10 |
| Period details | 2.83 | 2.42 | 0.22 | 8 |
| WebKit first Today, empty report caches | 42.65 | 37.06 | 5.25 | 9 |
| WebKit prepared Today | 3.26 | 0.55 | 2.56 | 10 |
| WebKit first history | 17.39 | 13.20 | 3.98 | 9 |
| WebKit next history page | 4.56 | 2.65 | 1.92 | 10 |
| WebKit navigate during pull | 25.57 | 17.82 | 8.38 | 10 |
| Pull to verified combined publication | 40.19 | 33.81 | 6.41 | 10 |
| Pull to complete new report | 44.95 | 36.64 | 9.82 | 10 |
| Backend empty-cache Today | 19.586 | 18.379 | 1.438 | 9 |
| Backend identical warm Today | 0.120 | 0.058 | 0.062 | 10 |

The trial package used a large partial ledger and active-day fixture.
Keep one-pass complete delivery. Controls made 11 redundant report
requests across ten captures; candidates made none. First report HTTP after
capture improved from 13.00 to 5.11 s. Slower capture screenshot readback
(24 to 641 ms) remains in the clock. Launch to first complete evidence
improved from 23.47 to 21.51 s; peak process-family RSS from 2,909 to
2,813 MiB. The only forecast comparison flag was reproduced on both sides
of a 30-second rounding threshold by the frozen evaluator at actual clocks.

WebKit used loopback, saved copies and synthetic changes, not WAN or live
sync. Keep serialized publication and independent usage and allowance
generations. Prepared Today cleared both display goals. History still has
a long tail (25.45 s candidate worst). The two largest All History reports
exceeded the old response buffer; both matched the buffer-only control.

Backend rows use a fixed-clock active day, ten alternating source pairs and
a separate excluded instrumented pair. Empty means seven derived caches
cleared, not cold filesystem or installation. The warm target passed; cold
missed both thresholds. All six presets, complete navigation and full CSV
matched after validating changing scope IDs. Keep exact cost-prefix and
quota reuse with conservative repair and bounded day storage. Set
`CODEX_USAGE_QUOTA_PREFIX=0` to disable the optional process-local prefix.

Reject the separate projection: ten earlier matched source cycles saved
1.82 s median and paid for the 2.31 s build, but active construction added
781 ms median to capture (limit 250 ms). No architecture migration.

Local checks: 3,308 Python, 104 extension and 16 publisher tests; 1,329
visual cases including 648 strict hover observations; packaged smokes,
cross-version repair and monetary parity. Narrow tooltip wrapping predates
this build and is separate from timing.

Keep dependency reuse opt-in. One offline macOS diagnostic: 314.62 s to
build vs 2.75 s to restore and verify without transfer or qualification.
Keep clean fallback and passive WAL observation.
The [release runbook](../release/qualified-promotion.md) covers the hosted
pilot. Windows packaged contention, fresh-runner hits, invalid-pin replay,
hosted dry-run and both public downloads remain open. No full release
speed claim, installation or deployment. Neither the eight-minute nor
fifteen-minute delivery target has been demonstrated.
