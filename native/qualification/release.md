# Native release checks

Use the repository root and a clean checkout with the complete Git history.
The original 2.14.0 source tree is an input to the migration test. These
commands use a native Rust 1.98.0 host, its C toolchain (MSVC on Windows),
the locked release tools and Node 24 dependencies. See the
[testing standard](../../docs/testing.md). Windows targets
x64, macOS targets ARM64. Use a disposable user profile and synthetic data.

```sh
uv sync --all-groups --locked
npm ci --prefix extensions/vscode
npm ci --prefix native/qualification --ignore-scripts
cargo fmt --manifest-path native/Cargo.toml --all -- --check
cargo clippy --manifest-path native/Cargo.toml --workspace --locked --all-targets --features usage-fleet/managed-export,usage-web/private-dashboard,qualification,usage-ledger/released-upgrade -- -D warnings
uv run --locked python scripts/native_notices.py --check
node --test native/packaging/executable.test.cjs
node --test native/private-host/test/*.test.cjs  # macOS
uv run --locked python scripts/qualify_rust.py darwin-arm64
npm run package:vsix:mac --prefix extensions/vscode
uv run --locked python scripts/verify-vsix-archive.py output/releases/codex-usage-companion-darwin-arm64.vsix darwin-arm64
```

On Windows use `win32-x64` and `package:vsix:win`. Do not use a
cross-compiled binary as proof. The release test runner exercises:

- Three separate groups: workspace, production admission and released upgrade.
  Every named case in [the native inventory](suite/rust-cases.json) must
  execute once in its group. Skips, ignores and filtered results fail.
- The workspace run includes `usage-fleet/managed-export` and
  `usage-web/private-dashboard`. Verify [the mapped replacement tests](../../scripts/verification/rust-retirement.json)
  and target-specific reader checks by name, not just suite size. The
  [test handoff](../../docs/adr/0078-private-rust-and-test-handoff.md)
  does not enable either private feature in the packaged agent.
- The production-only agent with synthetic home, settings, trusted probes
  and registration boundaries. Ordinary developer builds stay isolated.
- The original released writer and a snapshot reader. Adoption must keep
  committed data, reject subsequent legacy writes and prevent a missing
  or inconsistent receipt from silently reinitializing the ledger.
  See [recovery and handoff](migration/README.md) before upgrade testing.
- Executable format, imports, bundled SQLite identity, packaged ingestion,
  legacy upgrade, append, restart, export and WAL reclamation checks. These
  proofs bind to the collector actually placed in each VSIX.
- On both platforms run `node --test native/qualification/report/*.test.mjs`
  and `node native/qualification/report/audit.mjs --packaged` after packaging.
  Check each response against independent ledger facts and the navigation
  and CSV contracts. Replay separately to test cache consistency. Equal
  output alone is not evidence of correct totals. The ranking scenario
  also checks fixed orders, omitted totals and the destination of each
  project link. Verify visibility and bar scales in a real browser.

The [platform workflow](../../.github/workflows/package-vsix.yml) also runs
a disposable legacy service handoff, the [Windows desktop journey](windows/desktop/README.md)
on the produced VSIX and a separate native macOS editor against the frozen
package. A CLI or loopback smoke cannot replace an editor test. Do not use
a live home or personal registration for service acceptance.

Keep logs, VSIXs and receipts outside the source tree or in ignored output.
Follow [qualified promotion](../../docs/release/qualified-promotion.md) for
the complete producer inventory, retry rules and separate publishing step.

## Windows archive-marker collision

One Windows x64 load in the 3.1.3 collector encodes its displacement as
the four bytes of the PYZ marker. A section name or opcode match is not
proof. Require a single occurrence, the whole function's exact SHA-256,
the PE exception record and matching unwind bytes, and both adjacent
loads targeting the expected zero-initialized globals in writable,
non-executable data. That single instruction case cannot be combined with
the exception-record case below. Any other occurrence, including UTF-16,
still fails inspection.

The reference was derived independently from the verified 3.0.0, 3.1.0,
3.1.1 and 3.1.2 Windows packages. To reproduce, use each official collector
from its release receipt. The zero-based exception directory indices are
31558, 31579, 32861 and 33177, respectively. Each function is 1,528 bytes.
In a scratch copy of each function, identify the 62 little-endian signed
32-bit fields whose value plus the address just past the field resolves
into the virtual extent of the data section. In the
[pinned Windows build](https://github.com/Wenjun-Mao/codex_usage/actions/runs/51685121236),
the function starts at RVA 0xa346c0 and the data section at 0xfd3000.
The 34 low data offsets (0x51f through 0x673) moved by 0xc0, and the
28 high offsets (0x69e0 through 0x7110) by 0x100. All other bytes and
the unwind record are unchanged. Recompute the 62 displacements using
those locations. All four copies give the exact hosted hash pinned in
`native/packaging/executable.cjs`. Inspection does **not** normalize or
change the candidate. Any code drift needs separate review.

Replay the positive and negative cases against a verified 3.1.3 Windows
collector extracted from the VSIX, without launching it:

`node native/packaging/executable.test.cjs /path/to/codex-usage-agent.exe`

### Paired exception records in 3.1.4

The [bounded Windows inspection](https://github.com/Wenjun-Mao/codex_usage/actions/runs/51881522246)
of `8adfe99` found two exact hits. Both encode the same function RVA
`0x005a5950`: the first IP-to-state entry at file offset `0xf3dddc` and
[x64 runtime function](https://learn.microsoft.com/en-us/cpp/build/exception-handling-x64)
19169 at `0x101c68c`. Require the three measured section layouts, sorted
non-overlapping exception directory, exact function and cleanup bounds,
and references through the unwind and language-handler data. Check the
full 329 code bytes and all 108 bytes of both unwind records, function
descriptor and maps against their pinned digests. No candidate bytes are
modified or omitted from those hashes. An additional marker still fails.

Independent check: in the official 3.0.0 through 3.1.3 Windows collectors
the corresponding zero-based exception indices are 15956, 15973, 17956,
17737 and 19033. In the first qualified 3.1.4 candidate they are at 19117.
Use scratch copies only. In the function, resolve the two signed 32-bit
displacements at offsets 138 and 294 to the measured target RVAs
`0x4cdf10` and `0x26370` relative to the new start plus 142 and 298.
In the 108 bytes starting at the first unwind record, set the handler
RVA at 16 to `0xaff170`. Rebase the 32-bit fields at 20, 44 and 60 by
the change in unwind RVA (new `0xf3f388`); rebase 80, 84, 92 and 100 by
the change in function RVA. All six references produce both exact digests.

For the actual extracted 3.1.4 collector, run the following without launching
it. This also rejects changed code, records, directory bounds and new markers:

`node native/packaging/executable.test.cjs --exception-pair /path/to/codex-usage-agent.exe`
