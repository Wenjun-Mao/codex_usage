# Managed ledger handoff

The Marketplace collector adopts a ledger **once, in place**. It does not
support switching the adopted ledger back to a 2.x collector. In the R4
Windows qualification, returning to the released writer failed some
paginated-history cases. A successful ordinary append does not establish a
safe downgrade. See [writer fencing](../../../docs/adr/0068-ledger-writer-fencing.md).

## Before starting

- Stop the previous collector through its owner and confirm it has exited.
  Do not delete a lock or descriptor to force the switch. Keep the original
  session files and any existing recovery evidence.
- Allow room in the private state directory for **one full SQLite database**,
  including committed WAL pages and free pages within the database, plus
  checkpoint growth, journals and temporary work. Admission checks logical
  page count times page size, any checkpoint growth and a 16 MiB margin.
  Available space can change; this is not a reservation against other users.
- Allow time before the first descriptor. The bounded SQLite page-copy
  step has a 300-second deadline. Integrity checks and hashing take additional
  time. Restarts read and hash the sealed file once but do not copy it again.
  A local macOS release-build check with 1 GiB of synthetic padding took
  about 5.4 seconds through first capture and 2.1 seconds on restart. This
  isolates storage overhead, not representative accounting or a time limit.

## What changes

Only a Marketplace backend without an explicit test or standalone selector
uses this path. Under the collector, refresh and maintenance locks, before
interrupted-run recovery, descriptor publication or capture:

1. Validate an existing source read-only. For a supported ledger (schemas
   1 through 7), make a pinned online SQLite backup under a new
   `usage-ledger.sqlite3.schema-N-backup-*/` directory beside the database.
   Verify quick check, foreign keys, schema, revision, source and event
   counts, length and SHA-256. A valid backup has a sealed `ledger.sqlite3`
   and its published `snapshot.json`. These files are private user data.
2. Under `BEGIN IMMEDIATE`, recheck ownership, file identity, data version
   and backup facts. Commit any additive schema upgrade, the native writer
   guards and `ledger_meta.native_v3_pending` together with full SQLite
   synchronization. A fresh, empty installation uses the same guards and an
   explicit fresh origin; there was no previous database to back up.
3. Publish a matching, non-replacing `usage-ledger.sqlite3.native-v3.json`
   beside the live ledger. Only then activate `native_v3_adopted` and allow
   capture. The record binds the original file identity, adoption ID,
   starting revision and, when applicable, the exact recovery manifest.
   Neither a directory name alone nor an older unrelated snapshot authorizes
   a writer.

An interrupted copy is not a receipt. It remains separate; a retry before
the fence commits takes a new snapshot because the old writer could have
changed the source. A committed pending state can finish at its original
revision with its verified evidence, before or after external publication.
An active ledger with missing, conflicting, damaged or misplaced evidence
stops. Do not manufacture a marker, move the database alone, or use a newer
copy as the pre-upgrade backup.

## Compatibility

The released schema-7 epoch and its original SQL guards are unchanged.
Additional native-only triggers block old collector and parser mutations,
including prepared statements on pre-existing connections. Read-only
inspection remains available. The five disposable report tables
(`rendered_reports`, `allowance_event_costs`, `allowance_report_cache`,
`speed_html_cache`, `speed_report_cache`) and disposable report tracking
remain compatible with dashboard cache publication on **separate copies**.
This is not permission to run old capture or reset tools against live data.
SQLite triggers cannot defend against arbitrary DDL, a privileged owner
replacing files or an old tool that deletes a database.

Native offline fleet merging has a separate, single-use transaction on
newly created private staging files. It checks the copied main file and
WAL before use, keeps the original guards in the published report copy and
does not grant accounting authority to ordinary snapshot opens. This does
not make an unmodified Python fleet importer a compatible writer.

## macOS remounts

For builds with [ADR 0079](../../../docs/adr/0079-macos-ledger-volume-identity.md),
qualify and upgrade the private snapshot reader and any managed exporters
on that Mac **before** the collector. Start the managed collector once
while the original device number and inode match. On local APFS it adds
the protected `macos_apfs_identity_v1` pin without changing the v1 receipts,
schema or usage revision. Read-only startup does not enroll a ledger.

After a device number change, verify a normal capture and a new private
snapshot, then verify unchanged snapshot reuse. Older builds may refuse
the remounted file even though the receipts are unchanged. If the
original device already changed before enrollment or the evidence does
not match, stop and preserve the state as below. Do not edit the receipt,
drop the pin, reset, or rely on the inode alone.

To qualify on macOS, use a disposable local APFS volume and synthetic
profiles. Exercise both fresh and existing adopted ledgers. Enroll on the
original mount, remount with a different device number, and verify both
the managed writer and private reader. Verify that an unenrolled ledger
cannot cross that boundary and that a copy on a different volume is
refused even if its device number and inode match the old receipt.

## Recovery

Stop and confirm exit of the owner. Preserve the entire current private
state, SQLite sidecars, adoption record, sealed backup, rollouts and failed
attempts. Keep them together and private. Record the last verified current
revision, trusted totals and coverage gaps before making any decision.

Verify the original snapshot with the snapshot verifier. Test any restore
on a **separate working copy** of the verified pre-upgrade database, never
by opening the sealed file as a writer. It predates all later captures.
Compare subsequent rollouts, missing sources, retained historical facts,
quota, coverage and revisions against the current state. Reconcile changes
offline and repeat capture to check for double charging. If a complete
reconciliation cannot be demonstrated, keep both states and recover forward
with the matching native collector. Replacing the live database, clearing
guards and automatic replay with the old writer are not recovery procedures.

Explicit local-data reset is destructive, not rollback. It retires the live
binding with the ledger and leaves the private recovery directories in
place. There is no automatic cleanup or restoration of those directories.

## Local verification

Run from the release checkout with a private target directory. The required
release qualification needs the v2.14.0 Git object and the project's Python
environment. It archives only the pinned source into a disposable fixture;
it does not launch an installed collector or contact a live account.

```sh
export CARGO_TARGET_DIR="$PWD/output/v3-release/migration/target"
cargo test --locked --offline --release --manifest-path native/Cargo.toml -p usage-ledger -p usage-agent -p usage-fleet
USAGE_LEDGER_TEST_PYTHON="$PWD/.venv/bin/python" cargo test --locked --offline --release --manifest-path native/Cargo.toml -p usage-ledger --features released-upgrade --test released_rollout
```

The second test exercises the released Python startup, manual capture,
parser, read-only access, snapshot verification and private report rendering
after adoption and again after restart. The historical writer is the migration subject, not an
oracle for expected report or accounting results. The native release runner
executes this group separately on each supported platform.
