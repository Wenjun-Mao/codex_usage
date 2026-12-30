# ADR 0079: Managed ledger identity across macOS remounts

Date: 2026-12-30. Status: accepted.

## Context

On macOS a reboot or remount can assign a different device number to
the same local APFS volume. A v1 adoption binds the ledger to the exact
device and inode at startup. Treating that device number as permanent
can stop capture and every reader that verifies the adoption. Accepting
an inode alone is not safe: two volumes can issue the same file number.

## Decision

Keep the [writer fence](0068-ledger-writer-fencing.md) and both v1
receipts. Only a managed startup that passes the original identity and
adoption checks may add a local APFS pin. Store it in the protected
ledger metadata in the same transaction as startup. A pending adoption
still needs the original revision and recovery evidence before activation.

The pin is a domain-separated SHA-256 digest over the volume UUID, inode,
file creation time in nanoseconds and canonical receipt. It is a continuity
check, not a secret or a defense against a privileged rewrite or an exact
volume clone. Look up the volume using its mount directory, not a second
descriptor for the SQLite file. Closing another descriptor for that file
could release the process's SQLite locks.

- Check a present pin even when the old device number matches. A changed
  device number alone is acceptable only with the original inode, a
  matching pin and all existing evidence. Never mint a pin on mismatch.
- Without a pin, require the original device and inode. A managed reader
  never enrolls a file. Other operating systems retain their existing rules.
- Keep the actual open-file identity, replacement checks, maintenance
  locks and dashboard snapshot signatures mount-specific. A new device
  number invalidates snapshot reuse. A matching inode cannot grant detached
  writer access just because the device number differs.
- Do not rewrite either v1 receipt during a normal remount. An older
  reader can still fail on the next device change. Upgrade the
  [private readers](0078-private-rust-and-test-handoff.md) before relying
  on this behavior.

See the [handoff and recovery procedure](../../native/qualification/migration/README.md#macos-remounts).
