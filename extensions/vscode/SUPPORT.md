# Support

Use [GitHub Issues](https://github.com/Wenjun-Mao/codex_usage/issues) for Codex
Usage Companion support.

Include the extension version, operating system, status-bar state, whether a
legacy Codex Usage background service is registered, and redacted **Codex
Usage** Output channel text. If Plan Allowance differs from the Codex app,
include the meter's reading label, local observation time, and redacted probe
diagnostic.

For a capture failure, note whether the next scheduled or manual capture
succeeded. Keep compressed history pages in place and never attach them
to an issue. A verified history repair may take several captures.

Task Transfer was retired in 2.13.0. Existing chats and transfer files remain
untouched. Codex native handoff supports connected hosts with matching saved Git
projects, not offline recovery.

For a failed 3.x upgrade, keep the ledger and all adjacent backup directories,
receipts and sidecar files together. Report the error and available free space.
Do not run a 2.x collector on the upgraded directory or reset it for diagnosis.

Never attach raw Codex task JSONLs, `agent.json`, the durable ledger, recovery snapshots, receipts, Task
Transfer files, or unredacted logs publicly.
