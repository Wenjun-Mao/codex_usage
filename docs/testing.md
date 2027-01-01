# Testing Codex Usage

Use this standard for new work. For the migration decisions and measurements,
see [ADR 0081](adr/0081-native-test-standard.md) and the
[retirement audit](research/2026-12-31-suite-rebuild.md). Release commands,
host requirements and approval boundaries are in
[qualification](../native/qualification/release.md) and
[qualified promotion](release/qualified-promotion.md).

## Pick the smallest useful check

Start at the boundary the user observes. Reproduce the failure before changing
the product, then keep a regression that would fail on the previous behavior.
Use synthetic data, a fresh scratch profile and an unavailable Codex CLI unless
the test supplies its own stub. Never use real session folders, tokens, a real
OS registration or a user's editor profile as a fixture.

| Change | Evidence |
| --- | --- |
| Parser, ledger, identity or recovery | Rust integration test on a disposable real database. Check exact rows, invalid or interrupted writes, retry, restart and unchanged unrelated state. |
| Prices, credits, allowance, counters or rounding | Rust tests with hand-computed components and boundary cases. Check integer units before formatting, missing prices and totals across views. |
| Selection, ordering, paging or grouping | Rust tests on the full input *before* limiting. Check the displayed selection, order, shares, ties, remainder, full export and links. |
| Generated HTML, charts or input | Check the rendered result in Playwright with page script disabled. Check pointer and keyboard, focus, overflow, labels and values at narrow and wide widths. |
| Extension startup, commands or service control | Use the TypeScript extension tests, then a disposable editor with the matching package. Assert the user-visible result, not just command dispatch. |
| Release tools | Add offline positive and negative Node cases against the real command or validator. Exercise missing, altered, mixed and stale evidence; never call a live publisher from a test. |

### Example: price versus token ranking

The [cost-cutoff regression](../native/crates/dashboard/tests/comparison_ranking.rs)
has more projects than fit. The cost leader must fall outside the token cutoff.
A second [fixture](../native/qualification/report/comparison.json) separates
token, credit and cost leaders and includes prices that *display* alike.
Verifying a changed radio button, the first row alone, or equality between
two implementations with the same sort is insufficient.

Use at least one independent expectation. Input rows, explicit expected
orders, externally defined schema contracts and fixed arithmetic are suitable.
The [monetary tests](../native/tests/monetary.rs) check component charges;
the [packaged audit](../native/qualification/report/expected.mjs) computes a
small independent model from synthetic ledger facts. Do not call a production
price or sorting helper to construct its own answer. Replay and cold-versus-warm
comparisons are additional consistency checks, not independent answers.

### Example: a plausible subtotal

A report can balance all the way to the export and still omit a busy root
task. The [raw counter exercise](../native/tests/reconcile.rs) starts before
the ledger. Pair it with [interrupted recovery](../native/crates/ingest/tests/archive/commit.rs)
and [visible coverage](../native/crates/dashboard/tests/presentation.rs).
Assert what is still missing as well as what is present. Include a replay
with the same revision but a new local day or changed coverage.

The [second quality audit](research/2027-01-01-testing-quality.md) connects
historical regressions to their current tests. For accounting, recovery and
calendar changes, run the offline fault check below after fetching locked
dependencies. It builds disposable copies, checks the intended diagnostic
for each substitution and reruns restored witnesses. Keep the masked
negative control separate. A compile error is not a detection.

## Commands

From the repository root, use Rust 1.98.0, Node 24, Python 3.13, uv and the
native compiler. Keep a full Git checkout for the released-writer check.
Use the pinned dependencies, not global browser libraries.

```sh
uv sync --all-groups --locked
npm ci --prefix native/qualification --ignore-scripts
npm ci --prefix extensions/vscode
node native/qualification/node_modules/playwright-core/cli.js install chromium firefox webkit
```

Run only the relevant commands during development:

```sh
cargo test --locked --manifest-path native/Cargo.toml -p usage-dashboard --test comparison_ranking
cargo test --locked --manifest-path native/Cargo.toml --test monetary
cargo test --locked --manifest-path native/Cargo.toml -p usage-ingest --test differential --test released_inputs
cargo test --locked --manifest-path native/Cargo.toml --test reconcile
cargo test --locked --manifest-path native/Cargo.toml -p usage-ingest --test archive --test history --test returned
cargo test --locked --manifest-path native/Cargo.toml -p usage-query --test clock
node --test native/qualification/report/expected.test.mjs
node native/qualification/faults/run.mjs
npm test --prefix extensions/vscode
uv run --locked python scripts/qualify_checks.py metadata
uv run --locked python scripts/qualify_checks.py core
uv run --locked python scripts/run_visual_suite.py breakdown --output output/local/breakdown
```

For a broad change, run the workspace and both native qualifications per the
[platform guide](../native/qualification/release.md). Also run the
[full browser matrix](release.md#visual-gate). A plain workspace run does
**not** include the separate production and historical upgrade groups.
The local `core` command checks release tooling. Its Linux producer also runs
the named accounting subset and verifies the environment. For a complete
local preflight, stage new inputs in a disposable checkout, choose the last
verified release tag explicitly, and run `scripts/release_process.py preflight`
through uv with `--base vX.Y.Z --output output/local/preflight`. Local results
do not authorize CI, publication or a production switch.

## Keep the inventory honest

1. Review the change in behavior, the owner crate or test file, and one
   failing example. For visual changes retain an example that exercises the
   real input and a targeted fault that would have slipped past the old test.
2. Change only the relevant [case inventory](../native/qualification/suite/)
   alongside the test. Rust has common and platform-specific names grouped by
   build, plus a separate Linux selection. Node inventories identify the source
   and test name. Browser cases are specified independently in
   [visual_cases.py](../scripts/verification/visual_cases.py).
3. Check the actual run against the list. Do not generate an accepted list from
   the same run being verified. A missing case cannot be offset by an unrelated
   passing case. Treat skips, ignored tests, duplicate names, partial runs and
   unreported targets as failures. Document platform exclusions explicitly.
4. When retiring a check, state the obsolete assumption or name its replacement.
   Keep cross-process helpers inside a real test rather than counting a no-op
   helper as another pass. Do not count a second build of the same test as
   additional behavior coverage.
5. Record host, feature set, cold versus warm builds, elapsed time, failures
   and exclusions. Report case coverage separately from line or branch coverage.
   Keep raw host logs, screenshots and generated packages in ignored output.

There is no pytest suite to collect. Python runs release commands, checks
receipts and drives isolated hosts. The actual archived 2.14.0 writer is a
compatibility subject: Rust supplies the checks. It does not decide what the
current collector should calculate. Do not reintroduce a parallel Python
product implementation to generate expected results.
