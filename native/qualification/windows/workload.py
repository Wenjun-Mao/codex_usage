"""Synthetic, deterministic Windows dashboard workload and independent oracles."""

import csv
import hashlib
import io
import json
import re
import sqlite3
from contextlib import closing
from datetime import UTC, datetime, timedelta
from html import unescape

from audit import contract, require
from rollouts import ASTRA, SOL, append, filename

START = datetime(2026, 12, 11, 12, tzinfo=UTC)
STEP = 1_000
INCREMENT = 35_000
TASKS = 4


def line(at, kind, **data):
    return (
        json.dumps({"timestamp": at.isoformat(), "type": kind, "payload": data}) + "\n"
    ).encode()


def counts(total):
    return {
        "input_tokens": total * 7 // 10,
        "cached_input_tokens": total // 5,
        "output_tokens": total * 3 // 10,
        "reasoning_output_tokens": total // 10,
        "total_tokens": total,
    }


def event(index, total, delta, meter=None):
    info = {"total_token_usage": counts(total), "last_token_usage": counts(delta)}
    payload = dict(type="token_count", info=info)
    if meter is not None:
        payload["rate_limits"] = {
            "plan_type": "pro",
            "primary": {
                "used_percent": meter,
                "window_minutes": 10080,
                "resets_at": int((START + timedelta(days=6)).timestamp()),
            },
        }
    return line(START + timedelta(seconds=index), "event_msg", **payload)


class Workload:
    def __init__(self, p, n):
        require(2 <= n <= 18_000, "bounded, single-day fixture")
        self.n = n
        self.round = 0
        self.tasks = {}
        cwd = p.root / "synthetic-project"
        cwd.mkdir()
        self.project_key = cwd.as_posix().casefold()
        for index in range(TASKS):
            task = f"10000000-0000-4000-8000-{index + 1:012}"
            path = p.home / "sessions" / filename(task, task)
            self.tasks[task] = path
            with path.open("xb") as out:
                out.write(
                    line(
                        START,
                        "session_meta",
                        id=task,
                        cwd=str(cwd),
                        timestamp=START.isoformat(),
                    )
                )
                out.write(
                    line(START, "turn_context", turn_id=f"start-{index}", model=SOL)
                )
                for i in range(1, n + 1):
                    quota = (
                        5 + i * 20 // n
                        if not index and (i == 1 or i == n or not i % 10)
                        else None
                    )
                    out.write(event(i, i * STEP, STEP, quota))
        self.rollout = next(iter(self.tasks.values()))

    @property
    def total(self):
        return self.n * TASKS * STEP + self.round * INCREMENT

    def prepare(self):
        self.round += 1
        i = self.n + self.round
        data = line(
            START + timedelta(seconds=i),
            "turn_context",
            turn_id=f"switch-{i}",
            model=ASTRA,
        )
        append(
            self.rollout,
            data
            + event(
                i, self.n * STEP + self.round * INCREMENT, INCREMENT, 25 + self.round
            ),
        )

    def check_html(self, report):
        text = " ".join(unescape(re.sub(r"<[^>]*>", " ", report["html"])).split())
        for label in ("Total Tokens", "synthetic-project", SOL, f"{self.total:,}"):
            require(label.lower() in text.lower(), f"missing report value: {label}")
        require((ASTRA in text) == bool(self.round), "wrong model switch")
        require("Missing opening history" not in text, "false coverage warning")

    def check_csv(self, result):
        rows = list(csv.DictReader(io.StringIO(result["csv"])))
        require(len(rows) == result["row_count"] == TASKS, "CSV row count")
        require({r["agent_id"] for r in rows} == set(self.tasks), "CSV owner set")
        normalized = []
        for row in rows:
            extra = self.round if self.tasks[row["agent_id"]] == self.rollout else 0
            expected = counts(self.n * STEP + extra * INCREMENT)
            expected["reasoning_tokens"] = expected.pop("reasoning_output_tokens")
            expected["responses"] = self.n + extra
            for key, amount in expected.items():
                require(int(row[key]) == amount, f"CSV field {key}")
            require(row["project_labels"] == "synthetic-project", "CSV project")
            # The absolute project key varies with the disposable profile.
            require(
                row["project_keys"] == self.project_key,
                "CSV project key",
            )
            del row["project_keys"]
            normalized.append(row)
        normalized.sort(key=lambda r: r["agent_id"])
        return hashlib.sha256(
            json.dumps(normalized, sort_keys=True).encode()
        ).hexdigest()

    def check_storage(self, snapshot):
        size = sum(path.stat().st_size for path in self.tasks.values())
        expected = {
            "physical_file_count": TASKS,
            "task_tree_count": TASKS,
            "total_bytes": size,
            "root_bytes": size,
            "active_bytes": size,
            "descendant_bytes": 0,
            "archived_bytes": 0,
        }
        require(snapshot["schema_version"] == 4, "snapshot schema")
        require(snapshot["totals"] == expected, "storage totals")
        owners = {tree["root_task_id"] for tree in snapshot["task_trees"]}
        require(owners == set(self.tasks), "storage task trees")

    def audit(self, p):
        wal = p.db.with_name(p.db.name + "-wal")
        require(not wal.exists() or wal.stat().st_size == 0, "unsettled WAL")
        with closing(sqlite3.connect(p.db.as_uri() + "?mode=ro", uri=True)) as db:
            contract(db)
            rows = db.execute("""select model_key,count(*),sum(total_tokens)
                from ledger_usage_events join ledger_generations using(generation_id)
                join ledger_models using(model_id) where status='trusted' group by model_key""")
            split = {k: [n, v] for k, n, v in rows}
            require(
                split
                == {
                    SOL: [self.n * TASKS, self.n * TASKS * STEP],
                    ASTRA: [self.round, self.round * INCREMENT],
                },
                "model totals",
            )
            require(
                db.execute(
                    "select count(*) from ledger_sources where is_stale or is_missing"
                ).fetchone()[0]
                == 0,
                "stale sources",
            )
            runs = db.execute(
                "select outcome,files_parsed,source_bytes_read from capture_runs order by run_id"
            ).fetchall()
            require(
                len(runs) == 2 * self.round and all(r[0] == "success" for r in runs),
                "unexpected capture history",
            )
            if self.round == 2:
                require(runs[2][1:] == (0, 0), "reread an unchanged rollout")
            return {
                "by_model": split,
                "captures": runs,
                "db_bytes": p.db.stat().st_size,
                "wal_bytes": 0,
            }
