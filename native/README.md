# Codex Usage native backend

The VS Code package uses this Rust collector for capture, accounting,
storage and the rendered dashboard. Only the release build enables the
`marketplace` feature on the agent. With neither test selector set, this
mode can adopt the selected Codex home's ledger. The managed writer holds
a lock, verifies a pre-upgrade snapshot for existing data, then commits
the writer guards and binds the adjacent receipt. An interrupted handoff
must match the same ledger and its evidence before it can finish. The
Python reference is **not** a fallback writer for an upgraded database.
See [upgrade and recovery](../README.md#upgrading-from-2x).

## Run independently

Use the checked-in lockfile, Rust 1.98.0, a C compiler and the
cached Cargo dependencies. Run from this directory. A normal offline build
produces five binaries with bundled SQLite. It needs no Python environment.

```sh
cargo build --frozen --release --bins
target/release/codex-usage-agent --sqlite-runtime
```

The following example uses a new dedicated directory under an existing
canonical parent. Use a **new** name. Keep it outside repositories and
outside existing Codex and collector directories. Run in a private shell;
the example never redirects your normal Codex client.

```sh
umask 077
unset CODEX_USAGE_NATIVE_PROFILE CODEX_USAGE_NATIVE_SANDBOX CODEX_CLI_PATH
bin="$PWD/target/release"
profile="$(cd "$HOME" && pwd -P)/codex-usage-native-test"
"$bin/codex-usage-maintain" init-profile --root "$profile"
export CODEX_USAGE_NATIVE_PROFILE="$profile"
```

The marker is path-bound; initialization will not adopt an existing
directory. Do not move a live profile, link files from another profile,
or point two collectors at one ledger. The session directories start empty.
For an isolated replay put **copies of owned test rollouts** under
`$profile/.codex/sessions` or `$profile/.codex/archived_sessions`.
No home scan or copy of account settings is required. A tiny deterministic
example with no external inputs runs via `cargo test --frozen --test standalone`.

```sh
"$bin/codex-usage-agent" --capture-once
"$bin/codex-usage-maintain" integrity-check --ledger "$profile/.codex/.codex-usage/usage-ledger.sqlite3"
"$bin/codex-usage" summary --range all --json
"$bin/codex-usage" report --range all
```

The last command creates `exports/report.html` under the profile. It
won't overwrite a report. Use `--output` with a fresh path within
`exports/` for a second report. Treat reports, snapshots and qualification
data as private. When done, close the shell or unset
`CODEX_USAGE_NATIVE_PROFILE`. An admitted profile can be reused on restart.
There is no need to reinitialize it.

- The collector uses the profile's `.codex` and `settings/settings.json`.
  It does not automatically follow the ambient Codex installation or
  manage system services. A live probe is optional and **not** discovered
  via PATH. It requires an explicitly trusted `CODEX_CLI_PATH` inside
  this profile's `bin/`; without one, live readings are unavailable.
- `CODEX_USAGE_NATIVE_SANDBOX` is a different mode reserved for disposable
  test roots. Never set both. Qualification uses separate copies and fake
  probe responses, not a live account.
- The CLI and the authenticated API are separate entry points. The existing
  clients consume the API and HTML, not the Rust internal data structures.
  Use only synthetic data and disposable settings for tests.

## Where to look

| Executable | Responsibilities |
| --- | --- |
| `codex-usage-agent` | API 1, parent and lifecycle handling, settings, scheduled and manual capture, reports and navigation, CSV, storage jobs, legacy import and companion requests |
| `codex-usage` | Standalone analysis, grouped summaries, task and transition inspection, storage reports and script-free HTML export |
| `codex-usage-maintain` | Private profile initialization, preflight and explicit migration, snapshot creation and verification, integrity and passive checkpoint |
| `codex-usage-review` | Offline sandbox report, history, status and snapshot requests over bounded local process input |
| `codex-usage-fleet` | Offline fleet export, validation and combination; network transport remains with the host |

Two additional tools require explicit features: `codex-usage-private`
is the private service's snapshot, merge and report worker;
`codex-usage-export` is a read-only managed-account exporter. Neither is
a general-purpose collector, a default binary or an extension dependency.
See [private host integration](private-host/README.md) and
[ADR 0078](../docs/adr/0078-private-rust-and-test-handoff.md).

The Cargo workspace separates admission and persistence (`profile`,
`ledger`, `legacy`), ingestion (`ingest`, `probe`, `signals`), reporting
(`account`, `query`, `metrics`, `chart`, `view`, `dashboard`) and clients
(`agent`, `storage`, `companion`, `cli`, `web`, `fleet`).
Look at [capture.rs](src/capture.rs) for the write sequence and
[dashboard](crates/dashboard/src/lib.rs) for the pinned read transaction.
The binaries share Rust libraries; no request crosses a Python FFI or
starts Python to parse, value or render data.

## Accounting and recovery

- The ledger uses schema 7, writer epoch 1, parser 8 and cache format 11.
  Identity, ordered source records and retained authority matter more
  than the last filename. Missing opening history is a visible gap.
  The first untrusted cumulative value is an anchor. Proven later
  increments count; restored boundaries must not double count them.
- Report actions belong to their original settings, selection, authority
  and revision. Previously issued scopes are not permission to query
  a replacement ledger. Do not disable those checks to reuse reports.
- Explicit IANA zones have historical offsets. When available, the local
  zone also uses historical offsets instead of applying today's fixed
  offset to other dates. For reproducibility specify a named zone.
- The maintenance tool rehearses migration on a separate copy by default.
  An integrity check is **not** proof of compatible parser checkpoints.
  For a future handoff, stop and verify the old writer, preserve its
  source evidence and a verified snapshot, and test both directions on
  copies before transferring authority. Do not overwrite new captures
  with an old snapshot or open a sealed backup as a writer.

## Verification and distribution

```sh
cargo fmt --all -- --check
cargo clippy --frozen --workspace --all-targets -- -D warnings
cargo test --frozen --workspace
```

The [qualification guide](qualification/release.md) distinguishes the
isolated workspace, production-only tests and packaged editor proofs.
Only the matching agent ships. Neither the other binaries nor the Python
oracle is included in a production extension.
