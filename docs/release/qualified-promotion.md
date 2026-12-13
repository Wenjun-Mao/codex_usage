# Qualified VSIX Promotion

Status: 2.13.10 is published with both public target hashes verified. The
[latest receipt](2026-12-11-2.13.10-published.md) binds its qualified source,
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

A future release needs a separately approved new version in Python/extension
metadata, both lockfiles, changelogs and the independent release-history registry.
Do not reuse, move or overwrite the published `v2.12.2` tag/version. Source or
qualification-contract changes require fresh qualification of the exact new SHA.
Only authorized, scoped commits/pushes may establish that candidate on `main`.

## Nonpublishing Qualification

### Qualification Runtime Reuse

Both Linux runtime jobs provision the development headers for libffi, bzip2
and zlib before compiling CPython. The installed package versions participate
in the runtime fingerprint. A failed probe reports its last recognized
checkpoint without forwarding raw subprocess output.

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
A repository maintainer can install a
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

For acceptance, retain a successful cold qualification, a matched restored
qualification and a second hit on a fresh runner. Also exercise an invalid
pin and confirm the clean fallback completes qualification. Record producer
and pin setup, queue intervals, failed attempts, both platform preparation
intervals, total runner minutes, hosted freeze and exact-package native replay.
Run credential-free dry-run promotion with the new proof. Include independent
public byte checks only in the timing of a separately authorized release.

### On-Demand Coordinator

Use the retained, committed and pushed `main` candidate. Stage new code/tests
before preflight; unrelated untracked `apps/` and research reports are preserved.
Select the previous verified release tag explicitly:

```sh
uv run python scripts/release_process.py preflight --base v2.12.5 --output output/releases/NEXT-process
uv run python scripts/release_process.py prepare --base v2.12.5 --output output/releases/NEXT-process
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

```sh
gh workflow run package-vsix.yml --ref main
```

Record the actual run ID, source SHA and successful current attempt. Check early
metadata; complete core/accounting; both platform packages; screenshot/allowance,
speed, breakdown, overlay and hover suites; frozen hosted proof; and native macOS.
An overall green run without the complete expected gate/case inventories is not
proof. Native Windows UI remains an explicit coverage gap; Windows packaging,
collector smoke/archive/handoff checks remain required.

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
