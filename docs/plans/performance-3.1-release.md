# Performance 3.1: release latency

2026-12-14 | Release tooling only. This is not a version change, a request to
run Actions or evidence of a faster Marketplace publication.

## What to measure

The previous [2.14.0 release](../release/2026-12-12-2.14.0-published.md)
took 1h51m29s for the whole operator task, including other release work.
The retained coordinator observations recover these narrower, overlapping
intervals. They must not be summed.

| Interval | Observed |
| --- | ---: |
| First qualification dispatch intent to both verified public downloads | 100m30s |
| Final candidate dispatch intent to both verified public downloads | 34m32s |
| Final hosted qualification including native proof | 20m10s |
| Linux and Mac runtime steps, concurrent | 12m39s and 11m58s |
| Final local preflight | 4m50s |
| Four separate local inspections | 28.8s, 26.9s, 28.3s, 28.0s |
| Independent public verification including revalidation | 5m57s |

Earlier attempts and the work between dispatches account for nearly 66
minutes of the first interval. Fixing a regression is a reliability result,
not a measured speedup of a successful build. The old verifier stamped
catalog readiness 9.2 seconds before the coordinator completed the public
checks. It did not time the start of polling. Do not attribute all 5m57s to
the Marketplace.

Keep the [3.0 measurement rules](performance-3.0.md): require a matched
successful qualification saving of at least five minutes or a clear gain to
under eight minutes. Aim for under 20 minutes from a clean dispatch to both
verified downloads (stretch: under 15), and under 30 minutes from approval
for a routine release. Include operator decisions, failed attempts, source
preparation, queues, runtime production and setup costs in the broader
comparison. Record any missing intervals as unknown. A nonpublishing pilot
can measure qualification, not full delivery.

## Implementation decisions

1. Detect regressions cheaply. Rehearse the Linux native library and
   returning-inode accounting issues before expensive jobs. On a clean native
   build, check CPython's required module selections before PGO/LTO. Keep the
   complete test inventory, actual linkage and offline environment probes.
2. Reuse only pinned dependency runtimes. Independently review both artifacts
   against one successful producer attempt, then verify the same pairing from
   original gate receipts during freeze and reinspection. A clean fallback
   remains a legitimate build, not a hit. The producer cannot approve itself.
3. Overlap unrelated reads and layout tests, not publication operations. Keep
   the three hosted visual slots, serial journal writes, fresh mutable heads,
   strict local timing suites and required native replay. Never group job
   times into a wall-time claim. The 2.14.0 final visual job had 235 seconds
   of eligibility wait plus 145 seconds of work; even a free runtime would
   not remove that path through freeze and native proof.
4. Use a current local inspection once when explicitly combining preparation
   and a credential-free dry run. Compare again at explicit promotion. The
   post-upload verifier already retrieves and checks the original qualification;
   compare that complete result with the exact dry-run bytes. Both public
   downloads must match. Timing evidence cannot select a run, authorize
   promotion, hide an earlier attempt or permit redispatch.

## Local measurements

Diagnostics on December 14, 2026. None are an Actions run, a live pin,
or a Marketplace publication. The evidence is in ignored
`output/performance-3.1/` in the retained checkout.

| Work | Control | Candidate | Comparison |
| --- | ---: | ---: | --- |
| Full local preflight | 259.16s | 189.51s | Median wall, one versus two workers |
| Mac dependency runtime | 280.86s | 3.11s | One clean fallback versus median of three restores |
| Freeze producer proof | 551ms | 275ms | Synthetic, 48 reads in each arm |
| Prepare native input | 477ms | 282ms | Synthetic, 41 versus 39 reads |
| Inspect both VSIX packages | 566ms | 357ms | Synthetic, 50 versus 46 reads |

- `preflight-pairs-01/summary.json`: two copies of the same preflight
  implementation, in 1/2/2/1 worker order. Both pairs saved time (66.03s
  and 73.27s). All four runs passed the same 1,329 cases across seven
  inventories, including 648 strict hover observations per run and no
  deferrals. A matching immediate reuse took 1.26s to 1.59s. These are
  scheduler measurements, not release-to-release timings or reusable
  qualification evidence. Other release tooling changed after this comparison.
- `local-runtime.json`: one deliberately incorrect external digest triggered
  one clean Mac build from locally cached, authenticated source archives.
  Packaging took 2.96s, outside the restore intervals. All three restored
  installs passed tree, linkage and offline environment checks. The artifact
  transport was simulated. The hosted runner image, transfer cost, producer
  overhead and reuse frequency still matter.
- `linux-01/summary.json`: the clean builder took 504.07s in a disposable
  three-CPU Ubuntu ARM64 container without system SQLite headers, excluding
  package provisioning. Python 3.13.16 loaded SQLite 3.54.1 and OpenSSL
  3.5.9. The native-module, TLS, SQLite and offline environment probes
  passed. This is not a hosted x86-64 build or restore measurement.
- `proof-pairs.json`: ten alternating pairs per operation with a fixed
  10ms per synthetic read. The 2.14.0 and candidate readers returned the
  same canonical proof and exact files in every pair. No distinct endpoint
  was omitted. These numbers show overlap, not actual GitHub latency.
- `official-replay.json`: offline replay of the retained 2.14.0 catalog,
  official downloads and local packages preserved both platform records
  and all original files. The publication envelope reduced to the exact
  independently inspected qualification.

## Verification and rollback

Follow the [runbook](../release/qualified-promotion.md). Keep all pilot inputs
and receipts under ignored output. Record the clean producer interval, both
job costs, one cold qualification, an invalid-pin clean fallback and two
fresh-runner hits on the same source. Confirm actual restored inputs and
fresh package proofs; run the dry run only on the selected qualification.
Record repeated build cost if the runner image or source fingerprint changes.
Measure full delivery only on a separately requested version.

Clear approved runtime variables to return to unconditional clean builds.
Use one local visual worker to investigate scheduling differences and separate
prepare and dry-run invocations to troubleshoot the handoff. If any release
check fails or an upload is uncertain, stop and reconcile the saved intents.
Never remove a gate, replace a published package, or issue another upload
to improve elapsed time.
