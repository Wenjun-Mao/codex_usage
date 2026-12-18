"""Exact accounting, incremental capture and report checks on synthetic rollouts."""
import csv
from datetime import timedelta
from hashlib import sha256
from html import unescape
from io import StringIO
import json
import re
from urllib.parse import urlencode

from codex_usage.agent_paths import ledger_database_path
from codex_usage.ledger_schema import open_ledger
from collector_smoke_native import ready
from observed_speed_fixture import AT, TOKENS, append_rows, response, write_source
from packaged_agent_parallel_smoke import _records, full_oracle
from release.policy import canonical, require

REPORT = "/v1/report?range=all&theme=night&allowance_history=deferred"
FILES = 12
PER_FILE = 1000


def _date(index):
    return AT - timedelta(days=index % 2)


def _audit(path, run, pid):
    audit = json.loads(path.read_bytes())
    expected = {
        "version": 1, "capture_run_id": run, "parent_pid": pid, "engine": "native-rust",
        "sys_platform": audit["sys_platform"], "machine": audit["machine"],
        "usage_run": {"resolved_worker_count": 1, "worker_pids": [], "max_concurrency": 1,
                      "used_serial_fallback": False, "infrastructure_error": "",
                      "span_count": 0, "file_error_count": 0},
    }
    require(canonical(audit) == canonical(expected), "Missing or stale in-process Rust audit")
    return {key: audit[key] for key in ("engine", "sys_platform", "machine")}


def _read_run(db, run, status, reply):
    with open_ledger(db, read_only=True) as con:
        row = con.execute("select * from capture_runs order by run_id desc limit 1").fetchone()
        require(row["run_id"] == run and row["outcome"] == "success" and not row["error"]
                and row["completed_at"] == status["last_capture_at"]
                and row["ledger_revision"] == status["ledger_revision"],
                "Capture receipt does not match HTTP status")
        stats = json.loads(row["stats_json"])
        require(stats.pop("baseline_pending") is False and stats["direct_fallback"] is False
                and all(stats[key] == 0 for key in ("cache_errors", "worker_infrastructure_errors",
                        "worker_serial_fallbacks", "legacy_cleanup_errors", "deferred_files",
                        "resumable_files", "files_missing_retained", "files_removed"))
                and stats["files_total"] == FILES and all(stats[key] == row[key] for key in (
                    "files_total", "files_parsed", "source_bytes_read", "pending_files", "pending_bytes")),
                "Inconsistent or incomplete native capture stats")
        if reply is not None:
            require(reply["run_id"] == run and reply["outcome"] == "success" and not reply["error"]
                    and reply["status"]["ledger_revision"] == row["ledger_revision"]
                    and canonical(reply["stats"]) == canonical(stats), "Manual capture receipt mismatch")
        require(con.execute("select diagnostics from quota_reads where capture_run_id=?",
                            (run,)).fetchone()[0] == "quota_unavailable", "Failed synthetic probe")
        offsets = dict(con.execute("select file_key,byte_offset from parser_checkpoints"))
        count, tokens = con.execute("select count(*),sum(total_tokens) from ledger_usage_events").fetchone()
        fields = ("parse_bytes", "source_bytes_read", "files_parsed", "files_full_parsed",
                  "files_appended", "files_reused", "pending_files", "pending_bytes",
                  "file_errors", "append_fallbacks")
        return offsets, {
            "capture_run_id": row["run_id"], "ledger_revision": row["ledger_revision"],
            "agent_pid": status["agent_pid"], "request_kind": row["request_kind"],
            "completed_events": count, "total_tokens": tokens,
            "coverage_complete": status["coverage"]["complete"],
            **{key: stats[key] for key in fields},
        }


class Workload:
    def __init__(self, root, home):
        self.root, self.home = root, home
        self.db = ledger_database_path(home)
        project = root / "project"
        (project / ".git").mkdir(parents=True)
        (project / ".git/config").write_text('[remote "origin"]\n url = https://example.invalid/synthetic.git\n')
        self.files = {f"packaged-{i:02}": write_source(home, task=f"packaged-{i:02}",
                      count=PER_FILE, cwd=str(project), at=_date(i)) for i in range(FILES)}
        self.count = PER_FILE
        self.sources = self.hashes()
        self.oracle = None
        self.proof = {}

    def hashes(self):
        return {task: sha256(path.read_bytes()).digest() for task, path in self.files.items()}

    def verify_sources(self):
        require(self.hashes() == self.sources, "Native collector changed a source file")

    def append(self):
        self.verify_sources()
        for i, path in enumerate(self.files.values()):
            append_rows(path, response(self.count, at=_date(i), model="gpt-6-astra",
                                       response_id=f"appended-{self.count}-{i}"))
        self.sources = self.hashes()
        self.count += 1
        self.oracle = None

    def capture(self, client, desc, audit, stage, run, *, startup=False):
        reply = None if startup else client._request(desc, "POST", "/v1/capture", {})
        status = ready(client, desc)
        identity = _audit(audit, run, desc["pid"])
        if self.proof:
            require(all(self.proof[k] == v for k, v in identity.items()), "Changed native identity")
        self.proof.update(identity)
        offsets, row = _read_run(self.db, run, status, reply)
        self.verify_sources()
        sizes = {task: path.stat().st_size for task, path in self.files.items()}
        require(offsets == sizes and status["coverage"]["captured_bytes"] == sum(sizes.values()),
                "Native capture did not checkpoint every source to its exact end")
        # Reuse the independent result only across byte-identical unchanged/restart captures.
        if self.oracle is None:
            self.oracle = full_oracle(self.home, self.root / f"oracle-{stage}.sqlite3")
        require(len(self.oracle) == self.count * FILES and _records(self.db) == self.oracle,
                f"Native {stage} differs from the full serial oracle")
        self.proof[stage] = dict(row, corpus_bytes=sum(sizes.values()), checkpoint_bytes=sum(offsets.values()),
                                 oracle_equal=True)
        return row["ledger_revision"]

    def export(self, client, desc):
        export = client._request(desc, "GET", "/v1/agent-activity?range=all")
        rows = list(csv.DictReader(StringIO(export["csv"])))
        require(len(rows) == export["row_count"] == FILES
                and {r["agent_id"] for r in rows} == set(self.files), "Wrong CSV owner set")
        for row in rows:
            task = row["agent_id"]
            expected = {
                "input_tokens": TOKENS.input_tokens, "cached_input_tokens": TOKENS.cached_input_tokens,
                "output_tokens": TOKENS.output_tokens, "reasoning_tokens": TOKENS.reasoning_output_tokens,
                "total_tokens": TOKENS.total_tokens, "responses": 1,
            }
            require(all(row[k] == str(self.count * v) for k, v in expected.items())
                    and row["role"] == "Root" and row["root_task_id"] == task
                    and row["date"] == _date(int(task[-2:])).date().isoformat()
                    and row["project_keys"] == "https://example.invalid/synthetic"
                    and row["project_labels"] == "synthetic", "Wrong native CSV amounts or attribution")
        return export["csv"]

    def _html(self, report, revision):
        text = " ".join(unescape(re.sub(r"<[^>]*>", " ", report["html"])).split())
        expected = f"{self.count * FILES * TOKENS.total_tokens:,}"
        require(report["ledger_revision"] == revision
                and all(label in text for label in ("Codex Usage Report", "Total Tokens",
                        "synthetic", "gpt-6.1-sol", expected, "Observed Output Speed"))
                and ("gpt-6-astra" in text) == (self.count > PER_FILE)
                and "Missing opening history" not in text, "Stale or incomplete native report")

    def report(self, client, desc, revision, *, stale=None):
        def get(path, **kwargs):
            return client._request(desc, "GET", path, **kwargs)

        report = get(REPORT)
        self._html(report, revision)
        warm = get(REPORT)
        self._html(warm, revision)
        require(warm["cache_hit"] is True and warm["html"] == report["html"],
                "Native warm report did not reuse the complete HTML")
        nav = report["allowance_navigation"]
        require(nav["deferred"] is True and nav["actions"], "Missing issued allowance action")
        action = REPORT + "&" + urlencode({"allowance_action": json.dumps(nav["actions"][0],
                                                                         separators=(",", ":"))})
        if stale is not None:
            require(get(stale, expected_error=409)["code"] == "allowance_scope_expired",
                    "Previous native report action did not expire on append")
            history = get(action)
            require(not history["allowance_navigation"].get("deferred"), "Native history still deferred")
            self._html(history, revision)
        storage = get("/v1/storage/snapshot")
        size = sum(p.stat().st_size for p in self.files.values())
        totals = {"physical_file_count": FILES, "task_tree_count": FILES,
                  "total_bytes": size, "root_bytes": size, "active_bytes": size,
                  "descendant_bytes": 0, "archived_bytes": 0}
        require(storage["schema_version"] == 4 and storage["totals"] == totals
                and {t["root_task_id"] for t in storage["task_trees"]} == set(self.files),
                "Native storage does not reflect the captured sources")
        return action, self.export(client, desc)

    def after_shutdown(self):
        self.verify_sources()
        wal = self.db.with_name(self.db.name + "-wal")
        require(not wal.exists() or wal.stat().st_size == 0, "Unsettled native WAL after shutdown")
        with open_ledger(self.db, read_only=True) as con:
            require(con.execute("pragma integrity_check").fetchone()[0] == "ok"
                    and not con.execute("pragma foreign_key_check").fetchone(),
                    "Native ledger failed integrity checks")
