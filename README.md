# Codex Usage

Codex Usage is a local toolkit for understanding Codex token usage, model mix,
project activity, and task storage. The VS Code extension includes its own collector. Scheduled capture runs while
VS Code is open, including when the dashboard is closed.

Everything stays on your computer. Capturing usage does not call a model or the
OpenAI API.

![Codex Usage Companion dashboard](docs/marketplace/extension-usage-synthetic.png)

## Highlights

- **Persistent local history:** captured usage remains in the ledger after a
  source task is archived or deleted.
- **Low-I/O collection:** the default schedule runs every 15 minutes. Unchanged
  cycles inspect metadata but open zero JSONLs; normal appends read only guard
  windows and the new tail.
- **Immediate capture:** **Capture Usage** coalesces with any running capture and
  resets the next scheduled interval after success.
- **Fast reports:** preset and inclusive local-calendar custom ranges, project
  filters, theme changes, Agent Activity, and CSV export query the ledger
  without reopening task files. Long ranges retain a script-free **Week |
  Month** cost view inside the rendered report.
- **Observed Output Speed:** compare model-level output-phase tok/s with daily
  trends and seven-day hourly windows. Medians, middle 50% ranges and sample
  counts distinguish observed variation from insufficient timing evidence.
- **Agent Activity:** inspect daily token and response deltas, then export every
  selected agent-day row to CSV; the Daily Summary stays visible.
- **Image Generation:** count completed outputs, including parallel generations.
  Review image token, API-equivalent and Standard credit estimates alongside
  reported values. [Estimate basis](docs/adr/0043-image-generation-accounting.md#unmetered-outputs-in-312)
  explains the GPT Image 2 proxy, including its limits. Images never enter
  language totals, Project Economics or allowance forecasts.
- **Audio Generation:** count verified Sound clips once, including new
  extension audio. Compare requested seconds with tool time. Separate
  [Realtime estimates](docs/adr/0077-sound-receipts.md) are not Sound bills
  or observed credit deductions. Scheduled collectors resume historical
  receipt checks in short idle passes without fetching audio files.
- **Honest accounting:** Project Breakdown separates root tasks from structured
  subagents and stacks each role by model. Side chats remain disclosed under
  their parent root task when Codex stores no durable discriminator.
- **Task Storage:** inspect current disk use and explicitly analyze one selected
  task tree for history amplification and inline media.

## Install

Install [Codex Usage Companion](https://marketplace.visualstudio.com/items?itemName=wenjun-mao.codex-usage-dashboard)
from the VS Code Marketplace. Separate macOS Apple Silicon and Windows x64
packages each include the matching local collector; the native app, Python,
`uv`, and this repository are not required.

Intel macOS, Windows ARM64, and Linux are not supported in the 2.13.1 release.

## First Run And Legacy Service Handoff

Open **Codex Usage: Set Up Collector** from the Command Palette and select the
Codex home containing `sessions` or `archived_sessions`. The usual location is
`~/.codex` on macOS or `%USERPROFILE%\\.codex` on Windows. The collector uses
this home's existing `CODEX_HOME/.codex-usage/usage-ledger.sqlite3`; installing
the extension does not reset usage history or task data. Codex Usage supports
one active Codex home at a time.

If an older native preview registered a Codex Usage background service, the
extension can attach to its healthy collector. To retire that registration,
run **Codex Usage: Retire Legacy Background Service** and review the explicit
handoff prompt. Accepting unregisters only the known Codex Usage service and
waits for its writer to exit; if VS Code already owns the collector, it keeps
running. Handoff verifies the same home, ledger, and a successful capture.
Refusing leaves the service in place. Do this before uninstalling the old native
preview, and preserve the shared `.codex-usage` directory when uninstalling.
If handoff fails, follow the reported recovery action and retry after resolving
the error; **Reset Local Data** is not a handoff step.

The extension captures at the configured interval while VS Code remains open.
Closing the last VS Code extension host stops its parent-bound collector. On
reopening, capture resumes against the same ledger. Quota snapshots missed while
VS Code is closed may be impossible to reconstruct later; inspect the report's
observation timestamps before treating a quota history as continuous.

## Mac Restarts

On local APFS, start the updated collector once while the existing ledger
is still recognized. After updating, close and reopen VS Code when your
work is saved and check that **Capture Usage** succeeds. This lets version
3.1.5 recognize the same ledger if macOS renumbers the disk on a later boot.
If the previous collector already reports a replaced ledger, preserve the
entire `.codex-usage` directory and contact support. Do not reset local data
or edit the receipt.

## Upgrading From 2.x

Close older VS Code windows first. If you have a registered background
collector, use **Codex Usage: Retire Legacy Background Service** for its
explicit handoff. A healthy existing writer can remain in charge until
that handoff. Do not run two versions against the same ledger.

The first managed 3.x collector makes and verifies a recovery snapshot
of an existing ledger before changing it. Allow space for a full copy
plus SQLite working space. Large upgrades can take several minutes.
Keep the `usage-ledger.sqlite3.schema-*-backup-*` directory and the
`usage-ledger.sqlite3.native-v3.json` receipt beside the ledger under
`CODEX_HOME/.codex-usage`. These contain private data. Subsequent starts
verify the handoff, not a new backup of the upgraded ledger.

Older collectors cannot resume writing after the handoff. If the upgrade
stops, retain the entire directory, check free space and the **Codex Usage**
output, and retry with 3.x. Do not reset local data, delete the receipt,
or overwrite later captures with the old snapshot. For recovery, stop all
writers and work on a separate copy of the verified pre-upgrade snapshot.

## Capture And History

The collector reconciles active and archived task directories at the configured
interval. Filesystem notifications only mark paths as dirty; notification
callbacks never read task content. Overdue work after startup, sleep/wake, or a
watcher recovery produces one catch-up rather than replaying every missed tick.

Historical image and speed recovery participate in startup, scheduled, and manual
captures, sharing at most four 16 MiB rollout slices (64 MiB total) per capture.
Recent sources are prioritized while older sources and image owners make fair
progress. Missing or unmeasurable timing is explicit; previously captured usage
is unchanged. Deleted or untimed logs cannot supply missing timing evidence.

For a known gap in paginated usage, one separate read-only worker can
follow a chain of local pages, including `.jsonl.zst` predecessors. It does
not import unrelated archives. A later capture checks the file identities,
counter deltas, existing events and timing before installing the repair in
one transaction. An unsupported frame, ambiguous owner or conflicting
history leaves the verified totals in place. Recovery can take several
capture intervals; keep VS Code open and leave the original files intact.

The status header shows the last capture, next scheduled capture, pending files
and bytes, baseline progress, and stale-source warnings. Use **Capture Usage**
when you want current data immediately.

**History pending** marks the last verified project for a root task with
unread history. Its totals may be low even if subagent usage is visible.
The last verified date does not tell you when missing activity occurred.
A gap without a known project still affects overall coverage.

Run **Capture Usage before manually deleting a Codex task**. A scheduled interval
can leave an uncaptured tail of up to that interval. Once a generation is in the
ledger, its usage is retained when the JSONL disappears, but Codex Usage cannot
restore a deleted task.

The durable ledger lives at:

```text
CODEX_HOME/.codex-usage/usage-ledger.sqlite3
```

It uses forward, backup-protected migrations and is written only by the single
collector process. Task Storage content diagnostics use a separate disposable
database.

The bundled collectors use official SQLite 3.54.1. Idle maintenance advances
the WAL and reclaims eligible space only after readers and writers permit it.
It does not expire source history, impose a 512 MiB derived-data cap, sweep
database sidecars, or enable the deferred indexing backend.

## Usage

Open **Usage** to review:

- total, input, cache-read, cache-write, and output tokens;
- effective-dated API-equivalent USD and estimated Codex credits;
- daily and hourly patterns, with all-history costs switchable between local-calendar Monday-through-Sunday weeks and calendar months while the detail table stays daily;
- inclusive custom local-calendar dates, including single-day ranges, with
  daily charts through 90 days and readable Week/Month periods for longer spans;
- Agent Activity daily totals and a complete host-saved CSV for the selected
  range and project filter;
- ledger-only Project Economics with weighted all-project benchmarks plus
  project and model turn cost, density, coverage, and small-sample context;
- ledger-only Image Generation operations, outputs, model evidence, and
  expandable project coverage, including explicit incomplete-history counts,
  with image values never added to language totals;
- project totals and project transitions;
- root-task versus structured-subagent usage, split again by model;
- exact model details, including unknown or currently unpriced usage.

Use the calendar to choose a preset or **Custom date range**, and the theme
icon for Auto, Day, or Night. The Command Palette offers **Codex Usage: Select
Projects** and **Codex Usage: Export Agent Activity CSV**. A saved project
selection appears as **Filtered**; choose **All Projects** to clear it.
Warnings are grouped at the bottom of each view.

Custom dates use the configured local timezone, include
both endpoints, reject future dates, and do not accept arbitrary timestamps.
**Overview** defaults to API cost. Switch to Tokens to change the headline,
stacked root/subagent trend, heatmap and rankings without reading the ledger
again. Today and Yesterday distinguish repeated local hours by UTC offset.
For long ranges, **Week | Month** changes the grouping locally. The detailed
Usage & Allowance Breakdown has independent controls. The top 12 projects
and seven named models are ranked before the cutoff. Other combines remaining
models. Model colors stay stable. Expand Token Accounting for every row.

**API cost composition** shows the regular input, cached reads, reported
writes and output for the selected range and each project and model.
The cache read discount replaces only cached reads with regular input at
the applicable event rates and context tier. It is not a subscription
saving, additional charge or allowance estimate. Unpriced activity remains
in token totals. Partial amounts and shares use known prices only.

Project Economics counts distinct non-empty project/task/turn identities and
weights the all-project benchmark from measured, priceable turns rather than
averaging project averages. Blank turn IDs remain in totals and coverage but
not turn denominators; unpriced usage remains in token totals and coverage but
not cost denominators. Detailed Token Accounting is collapsed by default, and
**Cache Write (reported)** always means the value stored in the selected ledger,
not a value inferred from cache reads or reconstructed while rendering.
Date, Agent Activity, export, and project changes query SQLite. The CSS-only
Week/Month trend toggle stays local to the rendered report; speed Daily/Hourly
and window navigation use validated host commands and cached ledger queries.
**Capture Usage** updates the ledger and refreshes Usage. The Command Palette
reload command remains available without capturing task files; the Usage toolbar
has no separate reload icon. The report shows generation time and whether its rendered-result cache was used.
Pricing is bundled and effective-dated; the app makes no live pricing request.
Image pricing is similarly effective-dated and applies only when retained
upstream usage and model evidence support it; image prompts, paths, bytes, and
contents are not stored in the ledger.
The bundled table recognizes GPT-6 Astra from September 4, GPT-6 Sol and Luna
from September 22, and exact GPT-6.1 Sol from September 29, 2026. It applies
published Standard API input, cached input, cache-write, and output rates,
including the full-request long-context multiplier above 272K input tokens.
Earlier usage of each model remains unpriced. GPT-6.1 Sol's cached input is
priced at $0.10 per million tokens, half the GPT-6 Sol rate; its published
Standard credit rate is likewise 2.5 rather than 5 credits per million cached
tokens. See the [GPT-6.1 Sol model page](https://developers.openai.com/api/docs/models/gpt-6.1-sol),
[API pricing](https://developers.openai.com/api/docs/pricing), and
[Codex credit rates](https://learn.chatgpt.com/docs/pricing).
Exact GPT-6.1 Terra usage is recognized from October 26, 2026, using the same
UTC launch-date convention. Standard API input/cached/output estimates are
$1/$0.05/$5 per million tokens, with $1.25 for 30-minute cache writes and the
same full-request long-context adjustment. Standard input/cached/output credit
estimates are 25/1.25/125 per million tokens, with no separate cache-write
surcharge. See the [Terra model page](https://developers.openai.com/api/docs/models/gpt-6.1-terra).
Credit estimates use published Standard token rates; Codex Usage does not infer
plan-specific or Fast-mode multipliers because task records do not identify
them reliably. Estimates are not an OpenAI invoice and do not know the price of
your plan.

## Observed Output Speed

Model Details shows output-phase tok/s for the complete selected range and
project filter. Daily trends use local calendar days; Hourly uses navigable
seven-local-day windows, preserving repeated DST hours. Capture refresh retains
the selected granularity and window. **All Projects** includes newly discovered
projects; selecting every current checkbox remains a fixed subset.

Each point is the median of eligible responses, including reasoning output once.
At least 500 output tokens and five responses are required; five through nineteen
responses are marked small sample. Detail exposes the middle 50% range and task
counts. Gaps are missing or insufficient evidence, not zero speed. Recovery and
exclusion reasons stay in folded diagnostics.

The measure is client-observed output-phase speed, not pure server decoding,
first-token latency or whole-task throughput. Ambiguous, conflicting and
tool-overlapping evidence is excluded. Workload mix, routing, client timing and
missing logs limit comparisons; a trend cannot establish a rollout's cause or
universal improvement. No prompts, answers or reasoning text are retained.

![Synthetic observed output-speed chart](docs/marketplace/extension-speed-night-synthetic.png)

## Task Storage

Open **Task Storage** to see current physical JSONL usage by user-visible root
task tree. This inventory includes active and archived files, separates root
bytes from structured descendants, and is independent of the Usage date range.
It shares the selected project filter and theme with Usage; its reload icon
checks the current storage inventory without capturing token usage.

![Codex Usage Task Storage](docs/marketplace/extension-storage-synthetic.png)

Choose **Analyze** on one tree to measure compacted-history amplification,
inline-media evidence, large descendants, and active-root history risk. Analysis
is selected-tree-only, cancellable, local, and limited to one shared heavy-I/O
lane. It does not invoke a model or scan unrelated trees opportunistically.
The app labels history amplification only after a complete analysis finds at
least 1 GiB of compacted rows representing at least 50% of the tree's logical
bytes. Until then, the result remains visibly **Not analyzed** or incomplete.

For a large task:

- Use **Fork in Codex** when conversational continuity is the priority. A fork
  is not a backup and does not guarantee smaller storage.
- Start a fresh task with a concise handoff when reducing inherited context and
  future growth is the priority.
- Verify the replacement before manually archiving or deleting the original in
  Codex.

Codex Usage does not create, fork, archive, restore, or delete tasks.

## Task Transfer

Task Transfer was retired in **2.13.0**. Import, Export, Review Status and the
transfer CLI are no longer supported. Codex owns chat mobility; the companion
does not maintain a second registration or migration layer.

Existing chats, transfer folders, exported files and paired-transfer state remain
untouched. The saved transfer-folder path is preserved as inert legacy settings
data and is not accessed. There is no automatic migration, reimport or cleanup.

For ongoing work, use [Codex native host handoff](https://learn.chatgpt.com/docs/remote-connections#hand-off-a-chat-between-hosts).
It requires connected hosts and matching saved Git projects, transfers the chat
and Git state, and can interrupt active work. It is not an offline-recovery or
non-Git migration tool, and it is not a backup. Old exports remain user-owned;
older companion versions are not guaranteed compatible with future Codex releases.

## Legacy Migration

Onboarding discovers schema-8 caches from supported VS Code variants and prior
home-directory locations. Unique generations and retained deleted-source history
can be imported into the durable ledger. Identical overlap is deduplicated;
genuinely divergent history asks which cache takes precedence. Migration is
resumable and auditable, and legacy databases are never changed.

## Privacy And Updates

The extension has no telemetry, cloud backend, Docker service, Codex hooks, or
model calls. Session content, usage rows, project paths, and Task Storage
diagnostics stay local. The Marketplace extension updates through VS Code. See
[PRIVACY.md](PRIVACY.md) for the complete data boundary.

## Development

The TypeScript extension under `extensions/vscode` packages one
[native Rust collector](native/README.md) per platform. The Python
tools support offline qualification and packaging. Rust owns product
behavior checks; Node runs the editor and release contracts. Python is not bundled or invoked for dashboard reports.
Neither the executable nor its local protocol is a public API.

Use Rust 1.98.0 with native build tools on the target platform. See the
[testing standard](docs/testing.md) and [qualification guide](native/qualification/release.md) for the production
profile, compatibility tests and editor checks. From the repository root:

```bash
uv sync --locked --all-groups
cargo test --locked --manifest-path native/Cargo.toml --workspace --features usage-fleet/managed-export,usage-web/private-dashboard
npm ci --prefix native/qualification --ignore-scripts
uv run --locked python scripts/qualify_checks.py metadata
uv run --locked python scripts/qualify_checks.py core
uv run ruff check .
```

Run the extension gates and build the matching VSIX on its platform:

```bash
cd extensions/vscode
npm ci
npm test
npm run package:vsix:mac  # macOS Apple Silicon
# npm run package:vsix:win  # Windows x64
```

Architecture decisions are indexed in [docs/adr](docs/adr/README.md). Release
checks and handoff acceptance are in [docs/release.md](docs/release.md).

## Plan Allowance

Three compact conditional pace rows beneath each active meter show Recent (up to
60 minutes), Daily (up to 24 hours, with six-hour recency decay), and Cycle
(the entire observed coherent window, including idle time). Each shows its
actual observed span; Cycle does not assume the reset instant was captured or
invent a zero-percent starting point. All compare signed movement with the
captured reset in your configured timezone; they may disagree. They describe
what would happen if the measured pace continued, without promising future
usage. Sparse or conflicting evidence stays unmeasurable. Failed, stale or
expired predictions await fresh capture; opening a view does not restart them.
Method and evidence diagnostics stay in the existing allowance disclosure.

The account-wide Plan Allowance section shows active quota buckets and reset
metadata, plus the **Observed API-equivalent value of full allowance** when a
window has a valid priced fit. Fits need at least 10 percentage points; stronger
confidence also requires completed windows and the documented coverage and
sensitivity gates. If the newest window is not yet priceable, the headline can
show a dated **Previous window** estimate from the same limit, plan, and duration
series. It never borrows across series. Collapsed diagnostics list recent valid
priced windows, including current and provisional fits. Project and date filters
do not change this account-wide section.

The heading also shows the latest observed account-wide credit balance when
available, with exact precision on hover and older balances marked last known.
Folded capture details show adjacent balance changes, not authenticated bills.
These balances are separate from estimated token credits and banked resets;
history starts prospectively with live captures. Allowance fits stop before the
first reported-full quota reading, preserving raw evidence and ordinary costs
without attributing later usage to a payment source.

Captures use official Codex App Server metadata reads without a model turn.
Unavailable probes do not fail ordinary capture. Historical recovery checks
registered sources newest-first with bounded endpoint reads, up to 8 MiB per
capture, and resumes automatically. Recovery is partial, with provenance and
coverage disclosed. Upgrades back up and preserve existing usage and checkpoints.
Report navigation reads only the ledger. No account identity, authentication,
prompts, or content is retained by allowance collection.

This is a local workload-specific API-equivalent estimate, not cash value or a
contractual entitlement. Other-device usage, missing history, model mix, and
pricing can affect it. Lifetime account tokens are coverage diagnostics only.
