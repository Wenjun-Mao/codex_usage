# Native workers for the private dashboard

The existing authenticated host owns the UI, access checks, browser sessions,
refresh schedule, job queue and pointer publication. This directory contains
only the two Node process adapters and their synthetic tests. The host's
deployment configuration, installation paths, SSH registration, snapshots and
credentials are deliberately outside the repository. The service is not
part of the VS Code package.

## Build

From the repository root, on the intended platform with the locked toolchain:

```sh
# Private worker on the dashboard machine (macOS or Linux)
cargo build --locked --release --manifest-path native/Cargo.toml \
  -p usage-web --features private-dashboard --bin codex-usage-private
# Saved-capture reader on the exporting machine
cargo build --locked --release --manifest-path native/Cargo.toml \
  -p usage-fleet --features managed-export --bin codex-usage-export
```

The managed commands are distinct from the sandbox and standalone tools.
Do not convert a test profile into an adopted home, share a writer lock
with a worker, or pass a ledger path through a browser or SSH command.
Record the binary digests independently before staging.

## Host contract

Install `codex-usage-private` beside the host in a canonical owner-only
directory. The directory, executable and `state/` use mode 0700. Place
regular, single-link configuration files there with mode 0600:

- `native.json`: `version: 1`, the absolute `ledger` path matching the host,
  two ordered `peers` (distinct safe keys), the worker's `sha256` and
  optionally `project_group` for display only. Leave `fixture` absent for
  live use. No Python executable is configured.
- `transport.json`: one record per peer key. `alias` must match the
  host's SSH alias, `platform` is `windows` or `linux`, and `sha256` is
  the verified exporter digest for that peer. A fixture host uses a
  separate fixture source and no SSH transport.

`createWorker(root, config, peers)` verifies the installation and probes
health. Its `call` sends one UTF-8 JSON request (at most 256 KiB) to a
fresh process with no arguments. `stop` terminates outstanding children.
See [the dispatcher](../crates/web/src/private.rs) for the exact schema.
Only the host chooses generation IDs and the configured source. It
creates fresh `snapshot-` and `fleet-` directories with 32 lowercase
hex digits before staging. Never serve or overwrite a partial generation.

1. For `backup`, compare the previous signature, including audio and
   recovery evidence. Process the latest capture receipt even when the
   signature is unchanged. A failed attempt is not a new success.
2. `transport(root, sources, peers)` returns a reader and a stop function.
   `read(peer)` uses a fixed, noninteractive, host-key-checked SSH command.
   The remote executable lives in a private `export-<sha256>` directory
   below the collector installation. Verify the account, path and digest
   before invoking `export --saved --gzip`. The exporter reads committed
   evidence only; it cannot request a capture or change settings.
3. Limit both compressed and inflated data to 48 MiB per export. Stage
   each validated peer as a new `<peer>.json`. Use `merge` for each peer,
   then `all` with the pinned local generation. Require disjoint evidence,
   matching totals and valid bindings. An overlap is a refusal, never a
   partial combined report.
4. Bind publication to source generations, digests, coverage and capture
   freshness. Retain last-good state with a warning on failure. `query`
   serves the selected view; account-wide allowance comes from the
   combined generation. Expired scopes must not replay old actions.

## Acceptance and rollback

Use synthetic fixtures first. On macOS:

```sh
node --test native/private-host/test/*.test.cjs
cargo test --locked --release --manifest-path native/Cargo.toml \
  -p usage-web -p usage-fleet --features usage-fleet/managed-export,usage-web/private-dashboard
```

Before switching, compare the saved projections at matching captures,
then compare queries and recovery on disposable copies. Retain the
previous host, matching exporter commands, configuration and state.
Switch a fully prepared host as a unit after draining active requests.
Verify authenticated access and denial, per-source and combined totals,
capture ages, actions and a real scheduled refresh in a browser. If a
gate fails, drain the candidate and restore the previous host and its
own pointers together. Do not replace live ledgers with snapshots.
No fallback path starts Python in a native installation.
