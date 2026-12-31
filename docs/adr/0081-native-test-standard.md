# 0081: Native product tests and independent release evidence

**Accepted locally, 2026-12-31.** Follows [0078](0078-private-rust-and-test-handoff.md)
and [0080](0080-metric-aware-comparisons.md). This changes development and
qualification, not the shipped version, release approvals or supported platforms.

## Decision

Retire the pytest inventory and Python product tests in one change. Keep
one [testing standard](../testing.md). Put product checks in the owning
Rust crates, real host and extension checks in their existing tools, and
browser checks in Node Playwright against Rust-generated data. Keep named
offline tests of release safeguards. Do not maintain two executable product
specifications or automatically carry each old parameter forward.

The chart ranking incident showed why passing two implementations can mean
both are wrong. Expected values must be independent of the production
selection or pricing logic. Keep fixed boundary answers, raw-ledger accounting,
deliberately divergent metrics, and wrong-result controls. Verify the package,
not just a debug library. Check the final UI and exports in addition to totals.

The old collector still matters at a real upgrade boundary. Exercise the
specific released writer in a disposable profile. Rust checks the backup,
writer fence, restart and readable historical data. This is different from
using a reference renderer as the authority for every new report. Python
also remains in build, host and release orchestration. Neither requires
pytest or puts Python in the distributed collector.

## Consequences

- Native jobs require the reviewed case names in each build, not a minimum
  count. Preserve the older handoff's required witnesses. Node test identities,
  completion events and JUnit outcomes must agree. Reject incomplete evidence.
- Both native packages must pass report comparisons bound to their collector.
  A Windows desktop run and the separate Mac webview job remain mandatory
  for release. Never substitute local observations for hosted evidence.
- Local iteration can be focused. Requalify all affected targets after changes
  to a shared contract. A previous release receipt is not a pass for new code.
- Obsolete internals, old copy checks and duplicated assertions do not set a
  quota for future tests. Record changed coverage and timing separately. See
  the [audit](../research/2026-12-31-suite-rebuild.md) for the actual decisions,
  proof limits and timing scope.
