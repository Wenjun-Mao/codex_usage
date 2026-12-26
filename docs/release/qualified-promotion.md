# Qualified VSIX Promotion

Status: 3.1.4 is published with both public target hashes verified. The
[latest receipt](2026-12-25-3.1.4-published.md) binds its qualified source,
normal/dry-run proof, explicit promotion and retained before-upload intents.
The [2.12.4 receipt](2026-10-16-2.12.4-published.md) preserves its earlier proof.
The [2.12.3 receipt](2026-10-15-2.12.3-published.md) retains its earlier
failure/retry proof, accepted UI, completed approved live repair and immutable
timing exception. Historical proof never qualifies later source edits;
future candidates require their own version, authority and matching proof.
All pilots must pass before release use. This guide does not
authorize commits, CI, tags, publisher credentials or publication by itself.
Authority: [ADR 0061](../adr/0061-qualified-artifact-promotion.md),
[implementation plan](../plans/verification-and-release-efficiency.md) and
[historical release receipts](../release.md). Latest nonpublishing evidence:
[October 17 efficiency pilots](../research/2026-10-17-release-efficiency-pilots.md),
including two complete same-source qualifications, observer resume and one
credential-free dry-run. These do not replace published 2.12.5 packages or
authorize a live automated publishing canary. The
[October 15 source qualification](2026-10-15-source-qualification.md) and
[earlier pilot chronology](2026-10-13-qualification-pilot.md) are retained.

## Candidate Preparation

Use the retained checkout serially. Preserve unrelated owner changes and `apps/`.
Review the diff, run local focused checks then complete Python/extension tests,
Ruff, monetary parity/work checks and all visual/native/package gates. Use only
synthetic data and disposable profiles with in-memory secret storage.

A future release needs a separately approved new version in Python, VS Code
and Rust metadata, lockfiles, changelogs and the independent release-history registry.
Do not reuse, move or overwrite the published `v2.12.2` tag/version. Source or
qualification-contract changes require fresh qualification of the exact new SHA.
Only authorized, scoped commits/pushes may establish that candidate on `main`.

## Nonpublishing Qualification

### Native 3.x Packages

Follow the [Rust qualification steps](../../native/qualification/release.md).
Both native builds require the pinned toolchain, Cargo lockfile, reviewed
notices, production-only admission tests, released-writer recovery proof and
packaged collector and WAL checks. Windows must also provide two successful
editor journeys with the matching VSIX and embedded agent. Keep the
separate frozen-package macOS editor proof. Python remains a reference
and test driver. Only Linux core consumes a Python preparation receipt in
3.x. A 2.x runtime artifact is not a substitute for either Rust build.

### Standard 3.x Release Sequence

Use one coordinator and one immutable source per attempt. Overlap independent
checks, not approvals or publication writes.

1. Run focused regressions first. During hosted qualification, finish local
   gates and separately authorized offline rehearsals in isolated directories.
   Reserve a quiet window for timing-sensitive browser checks. Serialize Cargo
   feature sets sharing a target, or isolate the targets.
2. Rehearse the oldest deployed writer on disposable data. Check continuity,
   exact totals, recovery and a second pass. Preserve failed attempts. A
   source or contract change requires fresh proof.
3. Use the inspected pair for authorized integration checks while the
   credential-free dry run finishes. Require both, all local and hosted gates,
   and any required live compatibility checks before tagging. A private
   rollout needs its own authorization, recovery copy and verified startup.
4. With release approval, promote once. A read-only scheduled refresh check
   may overlap promotion only if it is not a prerequisite. Do not switch
   writers during the observation. Verify both public downloads, automatic
   refresh and each independently authorized collector rollout separately.

Measured with the [release timeline](#timing-a-release), from qualification
intent to both verified downloads:

| Interval | [3.1.3](2026-12-24-3.1.3-published.md) | [3.1.4](2026-12-25-3.1.4-published.md) |
| --- | ---: | ---: |
| Final candidate | 57m 18s | 37m 49s |
| All attempts | 2h 19m 28s | 1h 41m 45s |
| Within final candidate: dry run observed to promotion intent | 19m 35s | 3m 53s |

The shorter handoff accounts for 15m 42s of the difference. Runner and
catalog time also varied. These are two releases, not a guaranteed saving.
The intervals exclude development and post-publication fleet acceptance.

### Qualification Runtime Reuse

The dual-platform pilot below documents the 2.x contract. For 3.x, do
not enable a macOS Python runtime pin; the Linux core job uses the same
clean-build or independently verified restore policy.

Both Linux runtime jobs provision the development headers for libffi, bzip2
and zlib before compiling CPython. The installed package versions participate
in the runtime fingerprint. A failed probe reports its last recognized
checkpoint without forwarding raw subprocess output.
The POSIX builder also checks the pinned CPython configure results before
starting PGO/LTO, including SQLite, SSL, bzip2, zlib and ctypes. The post-build
linkage, native-module, TLS, SQLite and offline-environment checks still run.

Linux core and native Apple Silicon packaging can reuse the compiled CPython,
OpenSSL and SQLite dependency runtime. By default, both jobs build it from the
pinned upstream inputs. Windows continues through its native runtime builder.
The qualification jobs still sync the locked environments, run their complete
gates and build fresh candidate packages.

For an authorized nonpublishing pilot, dispatch `qualification-runtime.yml`
on reviewed `main`. Record the producer's source, runner images, wall and
runner time. After both producer jobs succeed, review the clean producer
source and both job summaries from the same successful run attempt. If a
producer job fails, rerun all jobs or dispatch a new producer run, then obtain
both pins from that successful attempt. A failed-job-only rerun advances the
run attempt and makes the successful sibling's older pin ineligible.

Before installing the pins, check both against the independently reviewed
40-character producer SHA, the two recorded summary pins and the local build
inputs. The following command reads GitHub; it cannot dispatch a workflow,
install a variable or run code from either archive.

```sh
uv run --locked python scripts/review_qualification_runtime.py \
  --run RUN_ID --attempt ATTEMPT --source REVIEWED_SHA \
  --linux-pin LINUX_ID:SHA256 --macos-pin MACOS_ID:SHA256
```

Retain the JSON alongside the pilot notes under ignored `output/`. It records
both job intervals, runner work, image identities, artifact sizes and expiry.
Review is not a grant of authority. Only an authorized maintainer can install a
reviewed `ARTIFACT_ID:SHA256` from that summary in
`QUALIFICATION_RUNTIME_LINUX` or `QUALIFICATION_RUNTIME_MACOS`. These
repository variables are the independent digest authority. The producer
workflow has read-only repository permission and leaves pin approval to the
maintainer. Clear a variable to restore its unconditional cold build.

The consumer checks the exact producer run, target, attempt and independently
pinned artifact bytes before extracting. The runtime must match the canonical
install prefix, runner image, toolchain, source pins and builder inputs. It
validates the complete extracted tree, checks the linked runtime and its
native modules, and launches an empty offline virtual environment before
accepting a hit. A missing, expired, incompatible or invalid artifact can
fall back to a fresh build. Transport outages, locked dependency sync and
package or test failures stop the job at their own steps. The
core and macOS gate payloads retain `runtime-preparation.json` with build or
restore status, elapsed time and available input and producer identities.
At freeze and inspection two restores must refer to distinct artifacts from
one producer run, attempt and source. A clean rebuild of either or both targets
is valid, but does not establish a matched cache hit.

For acceptance, retain a successful cold qualification, a matched restored
qualification and a second hit on a fresh runner. Also exercise an invalid
pin and confirm the clean fallback completes qualification. Record producer
and pin setup, queue intervals, failed attempts, both platform preparation
intervals, total runner minutes, hosted freeze and exact-package native replay.
Run credential-free dry-run promotion with the new proof. Include independent
public byte checks only in the timing of a separately authorized release.

Keep the SHA fixed. Use `prepare --runtime-pilot` with separate output
directories for the cold, fallback and two restored qualifications. The
selector reads only `QUALIFICATION_RUNTIME_PILOT_LINUX` and
`QUALIFICATION_RUNTIME_PILOT_MACOS`. Leave both absent for cold. For the
negative control, change one digest digit on each reviewed pin, preserving
the artifact IDs. Confirm the fallback reason on both targets. Use both
reviewed pins for the two hits. Remove trial values even on failure, preserving
any prior settings. Only enable the normal pair after pilot acceptance and
authorization. Pilot run titles are rejected at both publication boundaries.
Reserve the single per-candidate dry-run intent for the selected restored run.
No automatic dispatch, variable changes, upload, or fresh candidate version
is part of the review command.

### On-Demand Coordinator

Use the retained, committed and pushed `main` candidate. Stage new code/tests
before preflight; unrelated untracked `apps/` and research reports are preserved.
Select the previous verified release tag explicitly:

```sh
uv run python scripts/release_process.py preflight --base v2.14.0 --output output/releases/NEXT-process
uv run python scripts/release_process.py prepare --with-dry-run --base v2.14.0 --output output/releases/NEXT-process
```

`preflight` is local. On a fresh pass, it checks the release, workflow,
POSIX build and returning-file accounting regressions before launching browsers.
Hosts with at least eight logical CPUs use two workers for the independent
breakdown, screenshots/allowance and overlay suites. Speed and hover run alone.
Set `CODEX_USAGE_PREFLIGHT_WORKERS=1` for a serial comparison (or `2` to opt
in on smaller hosts). The worker count is part of the reuse identity. Per-suite
elapsed times overlap; compare `visual_wall_seconds`, not their sum.

`prepare --with-dry-run` requires authorization for both workflows. It checks
the completed qualification locally, checks main again and compares that exact
inspection with the hosted credential-free dry run in the same invocation.
It stops before any tag or publication. For a qualification alone omit
`--with-dry-run`. A later standalone `scripts/release_process.py dry-run`
always inspects again. A conflicting earlier dry-run intent stops combined
preparation before dispatch. Resume in the original process directory.

```sh
uv run python scripts/release_process.py dry-run --run RUN_ID --attempt ATTEMPT --output output/releases/NEXT-process
```

`prepare` reuses only matching complete local evidence; `--reuse PATH/preflight.json`
can select the same checked pass from another output directory. Full hosted gates
are never reduced. Each explicit prepare output identifies a nonpublishing run;
use a separate output only for a separately intended qualification, not blind retry.

Only after owner release approval, select the exact qualified run for promotion:

```sh
uv run python scripts/release_process.py promote --run RUN_ID --attempt ATTEMPT --output output/releases/NEXT-process
uv run python scripts/release_process.py resume --output output/releases/NEXT-process
```

Promote performs inspection/dry-run, exact-tag reconciliation, existing hosted
promotion, independent public checks and deterministic receipt generation. It
does not commit/push source or documentation or install an extension. Commit only
the generated receipt/status files after reviewing them. Resume never initiates a
new publication boundary. `--wait-seconds` bounds each workflow observation; exit 2
means pending reconciliation. No automatic retries or local publisher credentials.

`process.json`, canonical publication intents and timing evidence stay under
ignored `output/releases/`; don't delete/reset them after an uncertain result.
The checkout-wide lock covers different output directories. A new output cannot
erase prior publication intent. Recheck failed workflows or uploads manually
before any new side effect; catalog absence never permits re-upload.

### Timing A Release

See the [3.1 release measurements](../plans/performance-3.1-release.md) for
the 2.14.0 baseline, local comparisons, pilot targets and limitations.

List all candidate directories for one version in chronological order,
including failed candidates. Use an explicit approval timestamp with offset
only when it was observed. Add `--json` for machine-readable job intervals.

```sh
uv run python scripts/release_timeline.py output/releases/FIRST-process output/releases/FINAL-process
```

The reader works offline. It counts wall time from the first intent and from
the final intent separately, reports overlapping runner time, and never treats
an absent interval as zero. The coordinator retains failed-job diagnostics
when available. The last parallel job is based on finish offsets from the
same workflow creation time. It is shown only with complete, successful
parallel job clocks. The longest visual interval includes eligibility wait
and execution; on older records it need not be the job that finished last.
The optional `inspection/runtime-timing.json` reads the original
verified receipts; it does not participate in the proof. Compare matched
successful runs and report producer, setup, failed attempts, operator and queue
time separately. Do not add parallel build times to estimate wall savings.

After a successful promotion, the verifier reopens the dry-run evidence and
compares it with the complete fresh qualification from publication validation.
The verifier reads both public packages concurrently after both catalog
entries are ready. Each must match its catalog, original qualified bytes,
size and hash before either result is recorded. The public timestamp follows
both checks. `public/verification-timing.json` separates catalog polling from
downloads; the first successful observation survives later verification.
Older timestamps measured catalog readiness only. A dry run, timing file or
saved verdict never authorizes publishing.

### Journal Setup (Historical)

The fixed journals have already been initialized and pinned in
`scripts/release/journal-origins.json`. The following commands document that
one-time operation, not a normal release step; do not rerun them:

```sh
uv run python scripts/publication_journal.py bootstrap --domain production \
  --output output/releases/journal-production-origin.json
uv run python scripts/publication_journal.py bootstrap --domain pilot \
  --output output/releases/journal-pilot-origin.json
```

Bootstrap requires registered workflows and refuses any existing exact ref.
Never reset or recreate missing pinned history. The retained branches are data,
not checkouts or release tags. Commit the inspected pins, then qualify that exact
source SHA. The synthetic journal pilot is a separate nonpublishing action:

```sh
gh workflow run journal-pilot.yml --ref main
```

It writes only the synthetic journal, proves server refusal of a stale sibling,
and checks replay rejection. No Marketplace PAT, release tag or settings change
is involved. Production events start at 2.12.3, not previously published versions.

### Manual Nonpublishing Qualification

Use this alternative only for an explicitly authorized new dispatch. Never
run it to repeat an uncertain coordinator request.

```sh
gh workflow run package-vsix.yml --ref main
```

Record the actual run ID, source SHA and successful current attempt. Check early
metadata; complete core/accounting; both platform packages; screenshot/allowance,
speed, breakdown, overlay and hover suites; frozen hosted proof; and native macOS.
An overall green run without the complete expected gate/case inventories is not
proof. In 3.x verify the Windows desktop evidence inside its platform proof,
including launch, Capture, restart, ledger guards, WAL and cleanup.

Producer payload and receipt uploads have unique run/attempt names, immutable IDs
and digests, with original-job markers. Failed-job reruns may reuse earlier
successful executions only when this association and the selected job's execution
remain verifiable. Deleted/expired artifacts, absent markers, ambiguous origins,
changed bytes or newer executions with stale proof fail closed.

To inspect a completed normal candidate locally, without credentials or upload:

```sh
uv run python scripts/qualification.py inspect \
  --run RUN_ID --attempt ATTEMPT --output output/releases/inspection
```

This downloads and validates the exact packages and trusted native receipt.
`qualified-not-published` is not tag/publication approval. Artifacts currently
expire after 14 days; renew qualification instead of rebuilding on promotion.

## Tooltip Timing Policy

From source version 2.12.4, normal hosted qualification does not need a latency
exception or journal binding. Hosted WebKit observations use a finite two-second
functional limit; raw timings, per-phase maxima and the count at or above 250 ms
remain in the proof as `hosted-webkit-observed`, not a strict timing pass.
Chromium, Firefox, local browser checks and native VS Code retain the 250 ms guard.
All cases, functional assertions, process limits and raw-artifact validation stay
required. Policy is derived from the independently verified source version.

Legacy 2.12.3 evidence retains its exact source-bound exception and immutable
publication receipts. Do not prepare a new D4 binding for later versions or reuse
the old slot. Normal publication still requires all qualification, tag, source,
package and independently retained possible-upload checks. See
[ADR 0071](../adr/0071-hosted-tooltip-observation-policy.md).

## Read-Only Input Diagnostic

When input/observation latency fails without a confirmed product root cause,
preserve the failure and run one bounded diagnostic rather than rerunning until
green:

```sh
gh workflow run hover-input-probe.yml --ref main
```

This records original input/style markers plus the pinned SDK protocol sequence.
The diagnostic wraps each original test-side style expression with two renderer
performance-clock reads, without extra DOM/input calls or enabling product scripts.
The strict 250ms guard, complete harness sequence and script-disabled product
remain unchanged. Marker/debug overhead is uncalibrated and never subtracted.
Output is diagnostic-only, including any passing harness journal; no producer,
qualification or publication receipt is generated by this workflow.

## Failure And Retry Pilot

An explicitly synthetic, non-release probe can fail one named case on its first
attempt. The same input stays marked as a probe on every attempt, even though
the deliberate injection is disabled for retries:

```sh
gh workflow run package-vsix.yml --ref main \
  -f fail_case=chromium/single-day/night/1440
gh run rerun RUN_ID --failed
```

Inspect the failed case's completed inventory, current tuple, bounded DOM/focus/
hover diagnostics and screenshot. Prove only the failing visual job and required
dependents execute again; healthy platform packages must retain their original
producer identity. A failure remains a failure; no timeout is relaxed or blind
test retry added. Probe runs are permanently rejected as release candidates.
The command targets the runner's first case: Night precedes Day. The independent
case inventory is a set, not an execution-order contract; verify the raw failed
tuple and zero completed cases before the single approved failed-job rerun.

## Dry-Run Promotion

Before creating any tag or exposing publisher credentials:

```sh
gh workflow run promote-vsix.yml --ref main \
  -f qualification_run=RUN_ID -f qualification_attempt=ATTEMPT -F dry_run=true
```

The trusted publisher definitions on `main` inspect the selected exact proof.
The publish job is skipped and receives no `VSCE_PAT`. Keep the inspection
artifact, selected run/attempt, required case inventories and package hashes.
No package build or full test rerun belongs on the promotion path.

## Authorized Publication

Change `PROMOTION_ENABLED` only in reviewed, fingerprinted source. False still
refuses before proof transport/file access; True is not sufficient authority.
Require freshly qualified enabled/versioned source, explicit owner release
approval and any candidate-specific UI/live-data prerequisites before tagging or
publishing. Legacy 2.12.3 still requires its release-purpose D4 binding; later
normal candidates use ADR 0071, not a reused binding or a new mandatory exception.
No environment/input flag bypasses these gates. Do not delete retained history
or infer safe retries from surviving run counters/catalog absence.

Only after the new process is accepted and the owner explicitly authorizes a
release, create the matching version tag at the qualified SHA and dispatch:

```sh
git tag vNEW_VERSION QUALIFIED_SHA
git push origin vNEW_VERSION
gh workflow run promote-vsix.yml --ref vNEW_VERSION \
  -f qualification_run=RUN_ID -f qualification_attempt=ATTEMPT -F dry_run=false
```

Tag creation does nothing by itself. Validation requires immutable dispatch
SHA/ref/attempt as well as peeled tag/source/version
and main ancestry, approved workflow/contract, complete gates/cases, every original
receipt association, exact artifact/package/collector/assets, and trusted pinned
native replay. The fresh publisher revalidates actual upload bytes before its
credential-bearing step. Candidate artifact code is never executed by publishing.

The two targets are not atomically uploaded. A matching occupied target can be
reused only after its official hash is verified. An occupied mismatching target
stops; unvalidated catalog entries remain pending, not a reason to re-upload.
`publication.json` records partial uploads and failures without calling them
public success. There is no `--skip-duplicate` shortcut or rebuild fallback.
Never rerun preflight in an existing publication directory: it must not overwrite
possible side effects using stale cached history.

## Public Verification

```sh
node scripts/verify_marketplace_release.cjs \
  --qualification-run RUN_ID --qualification-attempt ATTEMPT \
  --promotion-run PROMOTION_ID --promotion-attempt PROMOTION_ATTEMPT \
  --output output/releases/public-verification
```

Verify the successful explicit-promotion workflow and original publisher marker,
revalidate qualified proof/tag identity, poll official validated entries, download
both versioned target packages, and compare to the qualified hashes and catalog
declarations. A successful upload is not a verified release; preserve pending
external propagation rather than republishing. Keep receipts/artifacts immutable
and use a newly approved higher version for corrections.
