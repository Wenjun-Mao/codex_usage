# Windows x64 desktop qualification

This is a two-launch **VS Code Desktop** test of the exact files in one VSIX.
It does not install an extension, run setup, test a service, or use a previously
running editor. The earlier service-handoff gate and the package verifier are
separate prerequisites. Do not give this step publisher credentials.

## Hosted producer

Run after archive verification and the separate handoff on the Windows package
leg (windows-2025, Python 3.13 x64), before packaging its evidence. From the
checkout root, in Bash:

```bash
node --test native/qualification/windows/desktop/controls.test.cjs
python -IBS native/qualification/windows/desktop/run.py --hosted \
  --vsix output/releases/codex-usage-companion-win32-x64.vsix \
  --output output/qualification/package-win32-x64/windows-desktop.json
```

Allow 10 minutes, a fresh output path and 2 GB free on the runner's local NTFS
temp volume. No pip, npm, Playwright browser install, cached host or system
editor is needed for this step. The controls test is safe offline, without a
Windows desktop. For the full offline tool suite, see [the testing standard](../../../../docs/testing.md). The last command requires the GitHub-hosted Windows x64
environment. It never switches sessions, creates a desktop, enables a service,
or requests OS-level input. The runner may have a non-input desktop: this is
evidence of the actual Electron workbench and rendered controls on that
desktop, not physical monitor output. Failure to create a usable workbench
is a failure, not permission to use headless mode.

The pinned [Microsoft portable archive](https://vscode.download.prss.microsoft.com/dbazure/download/stable/2a59476c9bfcb90b3ddc372c36762471b7dfad1c/VSCode-win32-x64-1.141.0.zip)
is VS Code 1.141.0, commit `2a59476c9bfcb90b3ddc372c36762471b7dfad1c`,
366,088,429 bytes, SHA-256
`30ef5f55c377452af33009d0a8ac29a15cf8f770782bff42fe987c30da272223`.
The download rejects redirects. The harness checks the archive before unpacking,
then the executable digest, portable metadata and running API version.
Changing versions requires reviewing both pins and retesting the controls.

## Foreground rehearsal

Use a new short, private staging directory on local NTFS outside user profiles,
with the same portable ZIP, an approved VSIX, and these files preserving their
paths from the checkout:

- This directory: `run.py`, `session.py`, `windows.py`, `adoption.py`,
  `artifacts.py`, `evidence.py`, `observer.cjs`, and `controls.cjs`.
- native/editor/webview.cjs and native/qualification/windows/{processes,workload}.py.
- native/qualification/handoff/{audit,profiles,rollouts}.py.
- For release mode only, extensions/vscode/package.json from the qualified source.

Open PowerShell **in the signed-in user's unlocked interactive Windows session**
in that directory. Leave both disposable editor windows alone. Never start a
task, service, session bridge or elevated shell to run this from SSH. Use an
independent approved digest, not one derived from the staged file. Example for
the private local-only R4, with the editor archive staged as host.zip:

```powershell
python -IBS native/qualification/windows/desktop/run.py --interactive `
  --host-zip host.zip --scratch . --vsix LOCAL-ONLY-rust-win32-x64.vsix `
  --sha256 b5810c7d468ecbf048a2a4edeae7df827ca90958d94aaa2cf1f05f4b0a664e4c `
  --output rehearsal.json
```

For the later qualified release, add --release, substitute its precise archive
and independently retained digest, and choose a new output. Local mode cannot
produce a hosted receipt. The agent is selected from the extension's exact
Windows asset, never a path override. Only R4 uses the sandbox selector and
marker. Both release modes require nonempty THIRD_PARTY_NOTICES.txt, a match
to the source manifest, no native profile selectors or marker, and a Rust
collector reporting managed_rollout=true and the exact package version.

## What passes

The [VS Code extension test entry](https://code.visualstudio.com/api/working-with-extensions/testing-extension)
runs outside the unchanged development extension. Home, user data, settings,
CLI override (absent), PATH, temporary files, portable state and extensions
are synthetic. Capture scheduling, updates and telemetry are off. There is
no workspace, scheduler call, shell command in the editor, credential import,
screen capture or global input. Use trusted packages only: this is path and
process isolation, not a sandbox for arbitrary code.

Each pass requires automatic startup activation and a transient agent owned
by the test extension host. The supervisor verifies Job membership, image
paths and both IPv4 loopback listeners before authorizing CDP. Only one
workbench and a webview with the package's own extension ID are eligible.
It clicks the status bar, checks the visible Total Tokens KPI, appends one
synthetic delta and clicks Capture Usage. No direct collector call substitutes
for UI input. Hit testing, active-tab checks and exact totals are mandatory.

| Pass | Visible tokens | Events | Parsed files (startup, manual) |
| --- | --- | --- | --- |
| First | 256,000 to 291,000 | 256 to 257 | 4, 1 |
| Restart | 291,000 to 326,000 | 257 to 258 | 0, 1 |

The test runner must exit normally, retire its whole Job, unpublish the
descriptor and release both ports before any emergency cleanup. A read-only
audit checks the capture sequence, revisions, trusted model splits, zero
settled WAL and the existing schema guards. Managed runs also require the
same active, file-bound Fresh adoption in SQLite and its sidecar on both
exits, initial revision zero, no pending adoption and the exact 108 managed
triggers. No adoption is permitted for R4.

## Evidence

Only exit 0 and a new canonical windows-desktop.json count. The package
consumer should compare the raw bytes to canonical JSON and invoke the pure
[validator](evidence.py) with independently verified inputs:

```python
validate_hosted(record, source_sha=source["sha"], package_sha256=package["sha256"],
                version=source["version"], agent_sha256=package["collector_sha256"])
```

The v1 record binds those pins, mode, target and pinned host to exactly two
ordered passes, positive advancing revisions, the UI and ledger values above,
managed adoption and cleanup. No paths, ports, receipt IDs, report content,
images, environment or credentials are included. The surrounding package
gate supplies run, attempt, source and artifact provenance. On failure, inspect
the bounded phase/step/site diagnostic, not the profile or raw editor logs.
The new trial tree is removed even on failure; input ZIPs are never deleted.
