# Accounting and recovery regression audit | 2027-01-01 UTC

This is a pre-release engineering record, not a qualification receipt. See
[testing](../testing.md) for commands and [ADR 0081](../adr/0081-native-test-standard.md)
for the division between Rust, extension, browser and release-tool tests.

## What escaped

- A large root task could stop advancing while subagents continued. Correctly
  ranking the rows in that ledger still produced a very small project. Earlier
  tests could start *after* the loss, compare two consumers of the same data,
  or test growth, restart and image receipts separately. Neither a balanced
  chart nor a successful timing scan establishes complete language coverage.
- The active allowance observation used the UTC date of an instant. Valid
  local reset times, an accurate chart and a correct fit did not constrain
  that label. A label and an expected answer derived by slicing the same ISO
  timestamp would both be wrong.
- The packaged CSV checker treated "This month" as month-to-date. Both the
  earlier and current range resolvers use the whole local month. These
  definitions agree on the last day of every month. On day one the checker
  failed against correct output. It now computes the last calendar day
  independently and has fixed midmonth, February and New Year examples.

## What older fixes contributed

Reviewed the [changelog](../../CHANGELOG.md), design decisions and selected
implementations up to 3.2.0. These are failure patterns, not a claim that
every previous bug recurred. Historical IDs refer to this repository.

| Record | What to retain or test together |
| --- | --- |
| `f6e1859`, `d7558a0`, `22057cb` | Retain missing history, replace only after a successful parse, and never transfer a checkpoint to a competing owner. Exercise a return after an earlier refusal. |
| `b0f0b11` through 2.14.0 | A checkpoint can legitimately outlive all of its transition candidates. Test a real released missing-file shape, not only a clean upgrade. See below. |
| `b349979`, 1.8.1 | Exclude replayed parent usage. Change a file *inside* the commit window, including during fallback; do not just append between two completed runs. Check both totals and per-agent rows. |
| 2.7.1 | An unavailable image history is not proof of zero operations. Use that same distinction for root tasks, retained reports and phone summaries. |
| 2.8.6, 2.8.7, `d06893b` | Device identity is not a continuity proof. Preserve the [append guards](../adr/0022-guarded-append-parser-checkpoints.md) and [volume binding](../adr/0079-macos-ledger-volume-identity.md). Late growth does not excuse a changed guarded prefix, ancestor or replica. |
| [ADR 0041](../adr/0041-custom-calendar-ranges-and-agent-activity.md), `b2eb6f0` | Re-evaluate moving selections even at the same revision. Carry the [observed speed](../adr/0053-observed-output-speed.md) partial-hour lesson to trend, heatmap and query buckets. |
| `270c3f4`, `fecd753` | An allowance sample's identity, freshness, fit and display calendar are separate properties. Check the visible span and the selected account data, not only the percentage. |
| `a35ad60`, `404ef1e`, `d9b20e4` | Preserve verified post-gap deltas. Do not treat a moved source as proof of a missing opening. Include compressed predecessors, bounded reads and distinct timing coverage. |
| `5c1b39a`, `6152940`, `8adfe99` | Count independent completions, not wrappers. One historical image can have both wrapper and backfill evidence. Conflicting evidence stays a refusal; media must not change language charges. |
| `1f8b1cb`, [ADR 0080](../adr/0080-metric-aware-comparisons.md) | Rank before truncation by the requested metric. A correct sort cannot reveal an omitted input: also check which events reached the comparison. |

### A released database that mattered

The 2.14.0 writer (`4562d4c8ac5e938be2ea3f571a41bb52250164cb`,
`src/codex_usage/session_cache_refresh.py` around line 299 and
`session_cache_generations.py` around line 144) removes candidates on
disappearance but keeps the count and usage. This case reproduced repeated
refusal on the old reader. The [minimal input](../../native/crates/ingest/tests/fixtures/missing-2.14.json)
was made with the unmodified archived writer, no network, a temporary home,
one fictional session, one work-directory change and one token event.
Run `capture_once` without a quota probe and with one worker, move the file
outside discovery, capture again, then extract the needed SQLite rows and
the original session bytes. Replace the temporary root with `@HOME@`.
The [Rust consumer](../../native/crates/ingest/tests/released_inputs.rs)
rebinds physical file facts on a disposable database. There is no Python
product suite or runtime dependency for this regression.

[Restoration](../../native/crates/ingest/src/stage/returned.rs) is limited
to a bound historical checkpoint with missing-owner evidence and a wholly
absent candidate set. Replay only to the old boundary. Compare the cumulative
counter, normalized event sequence, attribution and both counts before
swapping. The next tail cannot pay for a missing old row. Test partial
caches, changed labels, incompatible receipts and changes after refusal
[separately](../../native/crates/ingest/tests/returned.rs). A second unchanged
capture must do no additional source work.

## Six checks to keep

1. **Reconcile before rendering.** [Raw counters](../../native/tests/reconcile.rs)
   include repeated readings, distinct project identities and roles, priced
   and unpriced input. Compare individual trusted events, all six token
   fields, component charges, filters, selected HTML and agent-day CSV.
   Cold and cached agreement alone is insufficient.
2. **Interrupt recovery.** [Commit-window tests](../../native/crates/ingest/tests/archive/commit.rs)
   interleave an actual write and a generation swap. Accept proved active
   growth, leave later bytes pending, resume once and compare the next
   no-op. [Page tests](../../native/crates/ingest/tests/history.rs) split a
   canonical compaction across bounded reads; malformed envelopes, missing
   openings and unfinished records cannot become ordinary usage.
3. **Exercise the selected clock.** [Clock tests](../../native/crates/query/tests/clock.rs)
   compare UTC minute samples and precise edges across 2026 days with
   different adjacent midnight offsets in the pinned zones. Keep fixed
   Toronto year-end, positive offsets, repeated and skipped hours, and
   fractional transitions. Exercise the [editor](../../extensions/vscode/test/reportCalendar.test.js)
   with a different host clock. Test [month exports](../../native/qualification/report/expected.test.mjs)
   independently of the current wall-clock day.
4. **Check that the assertions fail.** The [fault runner](../../native/qualification/faults/run.mjs)
   requires a unique edit, clean baseline, intended failing test and
   diagnostic, and passing restored witnesses. This audit detected 25 of
   25 targeted faults with 14 distinct witnesses. Removing only the first
   of two redundant path guards was correctly masked; it is a separate
   control, not a detection. This is not a repository-wide mutation score.
   Browser checks also inject hidden, clipped or displaced coverage output.
5. **Expose incompleteness.** [Presentation](../../native/crates/dashboard/tests/presentation.rs)
   checks reporting near the totals and uses the last verified project key
   for a pending root, not an inferred share or an assumed date of loss.
   Role tooltips and accessible descriptions use the same coverage rule.
   Re-evaluate retained views when capture status or coverage changes at
   the same revision. Independently verify that the private phone projection
   conveys the warning without disclosing identifiers or paths.
6. **Measure at scale.** Permanent synthetic fixtures exercise the byte
   budgets and restarts. Separately, an isolated, read-only-input rehearsal
   checked a multi-gigabyte active history and compressed ancestors against
   independently decoded event tuples, prior trusted rows, selected dates,
   presentation and replays. Treat an absent predecessor as an unresolved
   gap. Keep any specifically authorized diagnostic copies outside the
   repository, deny access to originals from the test writer and discard
   scratch data. Never substitute a detached database for a managed ledger.

The fast preflight names the recovery, clock, coverage and reconciliation
suites explicitly. Run the independent offline fault check as well. Neither
a local preflight nor a supplemental cross-compiled run replaces native
platform qualification, release approval or a physical phone check.
