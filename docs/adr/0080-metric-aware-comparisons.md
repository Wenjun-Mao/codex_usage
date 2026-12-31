# ADR 0080: Metric-Aware Comparisons

## Status

Accepted 2026-12-31. Replaces the token-only membership rule in
[0038](0038-semantic-model-presentation-and-cost-scale.md). Retains
[0039](0039-shared-usage-comparison-scale.md)'s single, script-free control
and API cost default.

## Context

Resizing a fixed list of token leaders is not a cost comparison. A project
outside that list can be the largest source of cost. The old tests enforced
the fixed list and confirmed that the scale changed, not that the right
projects became visible.

## Decision

- Filter and aggregate before ranking. Rank all eligible identities by the
  selected measure descending, then by stable identity ascending. Use integer
  token totals and unrounded known USD or credits, never formatted labels.
- Project Breakdown shows the first 12 in that order. Independently scale
  root tasks and subagents against the visible projects. Indicate truncation.
  Token Accounting retains all rows in a stable order in both modes.
- Select seven named models by the same measure across the whole selection,
  keep them in rank order and assign stable colors by model identity.
  Aggregate the exact remainder in a separate Other bucket. Use the same
  membership in the legend, role segments and Model Mix. A model name is not
  a reserved identifier.
- The interactive Usage & Allowance Breakdown keeps its own budget of ten
  plus Other, its own selected metric (including credits) and drill-down.
  Overview does not change that control. Totals must reconcile despite
  different presentation limits.
- Show unpriced usage as unpriced, partial dollar amounts as known subtotals
  and undefined cost shares as unavailable. Never substitute tokens for a
  missing cost. Keep an empty role distinct from a role with unpriced usage.

Render only the bounded chart alternatives whose output differs. Hide the
inactive variant from layout, reading and focus order. Emit the controls and
full accounting tables once. This costs at most one extra bounded pair of
charts and needs no script, extra ledger query or input-file read. Invalidate
old rendered reports without resetting stored usage.

## Verification

Use independently specified rankings, including ties, filters, conflicting
leaders, missing prices and boundary crossings. Exercise real clicks and
keyboard navigation in both themes. Check visible rows, model membership,
shares and widths, not just the checked control or HTML attributes. Require
the same known amounts in accounting, daily and hourly summaries, economics,
the selectable breakdown and exported agent days. Agreement between two
renderers alone does not establish correctness.

See the [test quality audit](../research/2026-12-31-testing-quality.md)
for the regression cases, release checks and limits of the evidence.
