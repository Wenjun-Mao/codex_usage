# ADR 0082: Overview Measures and Cache Read Discount

Accepted 2026-12-31. Extends [0080](0080-metric-aware-comparisons.md).
No ledger, checkpoint, export or price-table migration.

## Derived measures

- Price a response once at the applicable historical rates, including the
  input threshold and any context multipliers. Retain ordinary input,
  reads, writes and output separately. Reasoning is already in output.
- For each eligible event, multiply its cached read count in millions by
  the difference between ordinary input and cached input rates. Hold the
  inclusive input count, context tier, write cost and output cost fixed.
- Add those differences, never average rates. The API equivalent without
  the discount is the known cost plus the discount. Divide the discount
  by that sum for a percentage reduction only when the denominator is
  positive. This is not a subscription saving, credit balance or bill.
- Show read coverage explicitly. Unknown rates do not imply a discount of
  zero. Distinguish an actual zero from an amount below display precision.
  Hide composition for contradictory counters even if combining the
  responses would mask the problem.
- Accumulate role measures alongside the existing summaries. Repeated
  hours use distinct UTC offsets in the trend and one wall-clock heatmap
  cell with both occurrences identified. Do not invent a skipped hour.

## Evidence

The [independent pricing cases](../../native/crates/query/tests/usage_intelligence.rs)
and [rendering cases](../../native/crates/dashboard/tests/overview.rs) check
the same component order, partial coverage, discount and calendar limits.
The [capture cases](../../native/tests/usage_evidence.rs) pin observed
snapshot attribution and deduplication behavior. Ambiguous cumulative gaps
do not justify rewriting historical usage. Test adversarial comparisons
in the real browser with no extra requests or active scripting.
