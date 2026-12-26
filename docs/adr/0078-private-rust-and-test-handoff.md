# ADR 0078: Private Rust Readers And Test Handoff

Date: 2026-12-26. Status: accepted.

## Context

Switching the VS Code collector did not switch the private service. Its
snapshot worker and saved-capture exporters still needed a Python runtime
and a second implementation of accounting. They must be able to read an
adopted ledger without becoming collectors, losing verified partial history
or changing the live writer's authority.

## Decision

Use two dedicated, opt-in executables outside the extension. The Rust
exporter reads the latest successful saved capture for its managed account.
The Rust dashboard worker snapshots one configured ledger, validates and
combines peer evidence and serves reports from detached generations. Use
the same accounting and rendering libraries as the extension. Keep access
control, the refresh schedule, SSH and the browser interface with the
existing private host. The bridge and build instructions are in
[native/private-host](../../native/private-host/README.md); installations,
peer names, credentials and data stay private per
[ADR 0009](0009-public-private-documentation-boundary.md).

- Require a pinned read-only transaction, an active adoption binding and
  a stable source. A running capture is retryable from a fresh snapshot;
  an identity or integrity error is not. Do not start capture, repair a
  ledger, follow a path from a browser or silently run a legacy exporter.
- Only publish validated generations. Keep the last good result marked
  stale when freshness cannot be established. Reject overlapping peer
  evidence instead of counting it twice. Keep missing history explicit
  and distinguish measured language usage from estimated media usage.
- Qualify the new readers beside the old ones. Compare saved exports,
  all individual views and the combined view, including navigation,
  coverage, filters, failures and automatic refresh. Switch the host and
  its peer pins together; keep the previous installation for an explicit
  rollback. Never roll back a collector ledger to restore a reader.

## Test ownership

Retire a Python case only when its behavioral assertions have a named
Rust owner and the replacement passes on both target operating systems.
One Rust test can exercise a full parameter matrix. The
[handoff manifest](../../scripts/verification/rust-retirement.json) maps
390 previously required cases and 20 additional collected cases to 193
Rust tests in 31 suites. Three image cases lacked complete Windows proof,
so they remain required in Python. Their three Rust checks are also required
in release qualification, bringing the native inventory to 196 checks in
32 suites. This is a reviewed substitution, not a timing target.
Keep the generated case map in one digest-pinned file so its before
and after inventories can be checked as a single amendment.

The Python baseline keeps all 2,513 nonretired required identities and
adds four checks for the handoff and qualification gates. Its amendment
test reconstructs the previous 2,903-case set before checking ADR 0076.
The native release verifier requires every mapped name to pass exactly
once, plus independent reader and deployment-boundary tests. A higher
total, ignored test or duplicate name cannot stand in for a missing case.

Retain independent differential checks, legacy upgrade fixtures, the
Python CLI/reference contracts and release tooling. None of them is
needed to serve production reports. Private host acceptance does not
replace native, packaged or hosted Marketplace qualification.
