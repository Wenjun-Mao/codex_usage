# Native release checks

Use the repository root and a clean checkout with the complete Git history.
The original 2.14.0 source tree is an input to the migration test. These
commands use a native Rust 1.98.0 host, its C toolchain (MSVC on Windows),
the locked Python test environment and Node dependencies. Windows targets
x64, macOS targets ARM64. Use a disposable user profile and synthetic data.

```sh
uv sync --all-groups --locked
npm ci --prefix extensions/vscode
cargo fmt --manifest-path native/Cargo.toml --all -- --check
cargo clippy --manifest-path native/Cargo.toml --workspace --locked --all-targets -- -D warnings
uv run --locked python scripts/native_notices.py --check
node --test native/packaging/executable.test.cjs
uv run --locked python scripts/qualify_rust.py darwin-arm64
npm run package:vsix:mac --prefix extensions/vscode
uv run --locked python scripts/verify-vsix-archive.py output/releases/codex-usage-companion-darwin-arm64.vsix darwin-arm64
```

On Windows use `win32-x64` and `package:vsix:win`. Do not use a
cross-compiled binary as proof. The release test runner exercises:

- The locked workspace, recording separately any opt-in differential tests
  not executed. Run the private reference tests only in their dedicated
  environment. They are not counted as hosted passes.
- The production-only agent with synthetic home, settings, trusted probes
  and registration boundaries. Ordinary developer builds stay isolated.
- The original released writer and a snapshot reader. Adoption must keep
  committed data, reject subsequent legacy writes and prevent a missing
  or inconsistent receipt from silently reinitializing the ledger.
  See [recovery and handoff](migration/README.md) before upgrade testing.
- Executable format, imports, bundled SQLite identity, packaged ingestion,
  legacy upgrade, append, restart, export and WAL reclamation checks. These
  proofs bind to the collector actually placed in each VSIX.
- On macOS run `node --test native/qualification/report/compare.test.mjs`
  and `node native/qualification/report/audit.mjs --packaged` after packaging.
  The five scenarios compare native report text, navigation, command scopes
  and exports to the Python reference over independent synthetic snapshots.
  This supplements the Python visual suites; it does not compare pixels.

The [platform workflow](../../.github/workflows/package-vsix.yml) also runs
a disposable legacy service handoff, the [Windows desktop journey](windows/desktop/README.md)
on the produced VSIX and a separate native macOS editor against the frozen
package. A CLI or loopback smoke cannot replace an editor test. Do not use
a live home or personal registration for service acceptance.

Keep logs, VSIXs and receipts outside the source tree or in ignored output.
Follow [qualified promotion](../../docs/release/qualified-promotion.md) for
the complete producer inventory, retry rules and separate publishing step.
