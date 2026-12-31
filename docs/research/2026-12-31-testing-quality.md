# Dashboard testing quality audit | 2026-12-31

> Historical, before the test rebuild. For current commands and coverage, see
> the [testing standard](../testing.md) and [retirement audit](2026-12-31-suite-rebuild.md).

Local investigation against the 3.1.5 sources. This is an unreleased change,
not a publication receipt. See [ADR 0080](../adr/0080-metric-aware-comparisons.md).

## Why the original checks passed

The comparison chart selected 12 projects by token count and only switched
bar widths. API cost was already the default, but the test for the first 12
used the same token order as the implementation. A keyboard check verified
the radio state, not the visible names or their order. A differential test
could also agree on the wrong answer because both implementations preserved
the original design. Nothing was missing from the ledger.

The failing example has 12 projects at 100,100 tokens and $0.0440 each,
and Render at 15,000 tokens and $0.4400. Render ranks 13th by tokens but
accounts for $0.44 / $0.968 = 45.45% of known cost. It must be first by
cost, outside the top 12 by tokens, and in the full table either way. This
is synthetic, not an estimate of anyone's missing usage.

## Audit and changes

Searched the tracked test and implementation trees for ranking, selection,
sorts, fixed caps, paging, checked controls and tests deriving expected order
from production helpers. Inspected the following contracts and exercised them
on fixtures. This was a targeted review of failure patterns, not a line-by-line
proof of every test.

| Surface | Risk or finding | Verification |
| --- | --- | --- |
| Project Breakdown | **Fixed:** selection before ranking; stale rendered caches. | 2, 11, 12, 13, 14 and 27 projects, reversed input, stable identity ties, filtering and full accounting. Cache versions change without changing ledger state. |
| Model Mix, legend and role bars | **Fixed:** a high-cost model could be merged into Other. Synthetic grouping could collide with a real name. | Metric selects and orders seven; colors stay bound to identity. An eighth model changes buckets. Check exact group totals, real Other, reserved-looking names and a large tail. |
| Input and focus | **Fixed:** the tooltip scroll region could cover labels and the preceding disclosure. Keyboard-only checks missed blocked clicks. | Click both labels, use both arrow keys and Tab, read focus and tooltip, open both accounting tables. Assert visible order, amounts, role shares and measured widths. |
| Missing or partial prices | **Fixed:** unknown or tiny amounts could look like known zeroes. | Check missing, partial, tiny positive, empty and zero cases. Compare headline, project, models, daily/weekly periods and hourly cells. Do not round partial coverage to 100%. |
| Usage & Allowance Breakdown | Ranking must precede ten plus Other. Floating-point token comparisons can lose an integer above 2^53. | Exact token comparison, distinct cost/credit leaders, 10/11/12 boundaries. Follow the actual issued links, compare visible top ten, Other amount and exact membership. |
| Trends | HTML or a selected radio alone does not prove a period changed. | Independently valued 16-day sample, crossing a price and month boundary. Three weeks become two months and back; the daily table is unchanged. |
| Activity, economics and CSV | Agreement on totals can hide reassigned usage. | Check projects in economics, daily roles, per-agent day, parent, role, label, tokens and project keys. No top-agent UI contract remains. |
| Storage | A small root with a large child must outrank a larger standalone file. | Rank whole trees with deterministic title/identity ties and retain details. The Python reference chart has a 12-tree cap; the native storage list need not share it. |
| Coverage and credits | A list cap can hide recent warnings or drop a needed predecessor. | Six recent labels, date/name ties; 101 credit-bearing reads plus a missing reading. Compare the final visible delta with the hidden predecessor; never bridge the overlay gap. |
| Other intentional limits | Not every cap is a metric ranking. | Checked page direction and rollover for allowance evidence, speed eligibility, and separate media accounting. Companion image groups disclose truncation; speed eligibility and capture work budgets do not define project leaders. |

## Independent evidence

The [fixed ledger](../../native/qualification/report/comparison.json) is a
second example. Its 15 events, 13 projects and eight models have **1,215,000
tokens and $1.1205**. Library01 leads tokens, Render leads cost ($0.4400) and
Library04 leads credits (11.0361 vs 11). The two largest costs both render
as $0.44. Expectations are independent of either renderer's sorting function.

- [Rust regression tests](../../native/crates/dashboard/tests/comparison_ranking.rs)
  exercise production queries, rendering and explorer navigation.
- [Packaged comparison checks](../../native/qualification/report/ranking.mjs)
  require the independent answers **from each implementation**, in addition
  to agreement between them. A report count alone cannot replace the ranking
  scenario, its commands or its export.
- [Browser checks](../../native/qualification/visual/comparison.mjs) use the
  compiled VS Code decorator with page scripts disabled. The release visual
  job uses a fictional reference report. The same checks were also run locally
  against the packaged native agent's decorated report, not a live editor.
- [Negative controls](../../native/qualification/visual/comparison-faults.mjs) introduce
  15 faults in a disposable browser DOM bracketed by clean passes. Initially
  six escaped: skipped focus, shifted dollars with the same total, incorrect
  model width, incorrect segment width, wrong visible role price, and matching
  but incorrect legend and model labels. All 15 are now rejected. Setup
  failures cannot count as detections. No scripts are added to the product.
- Test-name and browser-case gates reject substitutions that preserve counts.
  The historical Python-to-Rust retirement manifest is unchanged.

## Fast local checks

From the repository root, after the initial Rust build:

```sh
cargo test --locked --manifest-path native/Cargo.toml -p usage-dashboard --test comparison_ranking --test chart_replacement_comparison
cargo test --locked --manifest-path native/Cargo.toml -p usage-chart explorer_cutoff_uses_exact_selected_units
```

For release validation use the [native qualification guide](../../native/qualification/release.md)
and [visual checks](../release.md). Run the core inventory validator **as well as**
pytest. Do not replace complete target checks with these focused commands.

## What ran locally

Mac arm64, synthetic profiles, locked dependencies. The candidate was staged
and tested as a VSIX, not installed, published or given access to a live
ledger. Counts below overlap across layers and must not be added together.

| Layer | Result |
| --- | --- |
| Production Rust workspace, release build | 823 passed. All 34 normally ignored reference cases also passed in a separate offline run. |
| Marketplace feature and migration | 14 passed plus the released-ledger upgrade test (also in optional coverage). |
| VS Code | 154 extension tests passed. Verified archive; all 33 compiled JS files and the native collector matched the tested inputs. No Python shipped. |
| Packaged Rust vs reference | 186 comparisons over six scenarios, 119 reports, 50 CSV pairs, 23,562 command links examined, zero disagreements. The ranking scenario required seven reports, 464 links and a CSV pair. |
| Browser and layout | 1,347 required cases: 720 breakdown, 252 allowance, 162 speed, 90 overlay, 72 hover/focus, 33 screenshot/interaction and 18 economics. No deferred hover observations. Native decorated ranking HTML also passed the 18 browser/theme/width combinations and negative controls. |
| Additional checks | Packaged collector admission, WAL and restart smoke checks, speed parity and work budgets, 38 Node helper tests and 23 Windows desktop helper unit tests on macOS. These are not a Windows run. |
| Core development checks | 3,254 pytest cases passed, zero skips. Independently checked the required inventory against JUnit output. |
| Negative comparisons | Applied the same corruption to both report results locally. Independent checks rejected token-ranked cost, reassigned dollars, an incorrect headline, daily total, missing economics row, wrong agent ID or project key, and missing comparison CSS. |

The private phone app is not part of the VSIX. Separately, its unchanged client
was exercised offline with a last-by-tokens project leading cost, and different
model leaders. Top five, all seven, collapse and model order passed in all three
periods on Chromium, Firefox and WebKit. No private report or network access was
needed. This is not a physical device, login or deployment test.

## Cost of testing

Rust owns the shipped collector, accounting and HTML. The extension is
TypeScript compiled to JavaScript. The Python suite includes the retained
reference, legacy migrations and test/release tools. Some Rust qualification
cases also use historical Python fixtures. A count of pytest cases is not a
count of production Python dependencies or a count of eligible replacements.

- The two focused Rust commands above took **1.13 s** combined with warm debug
  builds. These 13 tests exercise the ranking behavior directly.
- The standard Mac Rust qualification command took **44.92 s** warm. The prior
  run took 70.26 s including 18.30 s of workspace compilation. Optional cases
  were run separately, outside these timings.
- A standalone full Python core run took **124.95 s** wall-clock (124.54 s
  reported by pytest), including process startup and evidence generation,
  without another test job running. No dependency installation or Rust build.
- Three other core runs took **127.69, 127.89 and 133.04 s** in pytest with
  dependencies already installed and some overlapping local work. In the
  127.89 s run, the ten slowest tests accounted for about 16.8 s. The 11
  ranking cases in the reference suite totaled about 0.03 s in JUnit.

Use focused native checks while iterating. Keep full verification before a
release. The two suites exercise different behaviors; their elapsed-time
difference is not a rewrite savings estimate. Follow the
[test ownership policy](../adr/0078-private-rust-and-test-handoff.md) before
retiring Python cases. Preserve independent tests for shared blind spots.

No Windows machine, hosted CI, live editor adoption, sign-in or release was
used. Local results do not substitute for the normal cross-platform release
checks.
