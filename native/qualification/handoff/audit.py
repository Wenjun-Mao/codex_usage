"""Closed-writer SQLite checks independent of either parser or its serializers."""

import hashlib
import json
import sqlite3
from contextlib import closing
from dataclasses import dataclass
from datetime import datetime

from rollouts import ASTRA, FORK, PAGE, SIBLING, SOL, THREAD

PAGE_KEY = "codex-usage:page:" + PAGE
CHILD_KEY = "codex-usage:page:" + SIBLING
# Sorted (name,sql) from the 123 v2.14.0 schema-7 authority triggers.
GUARDS = "50b8988eb97b93450602dfb479fc611f47d495a1752792fc31fe6d09f14b6faa"
COUNTERS = (
    "input_tokens",
    "cached_input_tokens",
    "cache_write_input_tokens",
    "output_tokens",
    "reasoning_output_tokens",
    "total_tokens",
)

# Explicit component oracle, independent of the cumulative fixture generator.
DELTAS = {
    10: (7, 2, 1, 3, 1, 10),
    20: (14, 4, 2, 6, 2, 20),
    30: (21, 6, 3, 9, 3, 30),
    60: (42, 12, 6, 18, 6, 60),
    100: (70, 20, 10, 30, 10, 100),
}


def require(ok, label):
    if not ok:
        raise AssertionError(label)


def contract(db):
    require(db.execute("pragma integrity_check").fetchall() == [("ok",)], "integrity")
    require(not db.execute("pragma foreign_key_check").fetchall(), "foreign keys")
    meta = dict(db.execute("select key,value from ledger_meta"))
    cache = dict(db.execute("select key,value from schema_meta"))
    require(
        (
            meta["schema_version"],
            meta["accounting_writer_epoch"],
            cache["schema_version"],
            cache["parser_version"],
        )
        == ("7", "1", "11", "8"),
        "epochs",
    )
    guards = db.execute("""select name,sql from sqlite_master where type='trigger'
        and name glob 'codex_writer_*' order by name""").fetchall()
    require(
        hashlib.sha256(json.dumps(guards).encode()).hexdigest() == GUARDS, "guard SQL"
    )
    return meta


@dataclass(frozen=True)
class Fact:
    key: str
    second: int
    turn: str
    model: str
    amount: int

    def projection(self, index, cwd):
        child = self.key == CHILD_KEY
        return (
            self.key,
            index,
            (1796990400 + self.second) * 1000000,
            FORK if child else THREAD,
            THREAD if child else "",
            "subagent" if child else "root",
            self.turn,
            self.model,
            cwd.as_posix().casefold(),
            cwd.name,
            str(cwd),
            *DELTAS[self.amount],
        )


ROOT = Fact(THREAD, 2, "origin", SOL, 100)
OPEN = Fact(PAGE_KEY, 5, "early", SOL, 20)
EARLY = Fact(PAGE_KEY, 6, "early", SOL, 30)
TAIL = [Fact(PAGE_KEY, 8, "late", ASTRA, 30), Fact(PAGE_KEY, 10, "late", ASTRA, 60)]
LAST = Fact(PAGE_KEY, 11, "late", ASTRA, 20)
CHILD = [Fact(CHILD_KEY, 5, "early", SOL, 20), Fact(CHILD_KEY, 6, "early", SOL, 30)]
FULL = [ROOT, OPEN, EARLY]

LEDGER = """select source_key,source_record_index,timestamp_us,task_id,parent_task_id,usage_role,
    turn_id,model_key,project_key,label,cwd,input_tokens,cached_input_tokens,cache_write_input_tokens,
    output_tokens,reasoning_output_tokens,total_tokens,timestamp
    from ledger_usage_events join ledger_generations using(generation_id)
    join ledger_sources using(source_id) join ledger_models using(model_id)
    join ledger_contexts using(context_id) join ledger_projects using(project_id)
    where status='trusted' order by 1,2"""
CACHE = """select file_key,record_index,timestamp_us,session_id,coalesce(parent_thread_id,''),
    usage_role,turn_id,model,project_key,project_label,cwd,input_tokens,cached_input_tokens,
    cache_write_input_tokens,output_tokens,reasoning_output_tokens,total_tokens,timestamp
    from usage_records order by 1,2"""


def facts(db, pages, expected):
    rows = []
    for key in sorted({event.key for event in expected}):
        events = [event for event in expected if event.key == key]
        rows.extend(event.projection(i, pages.cwd) for i, event in enumerate(events))
    for name, query in (("ledger", LEDGER), ("cache", CACHE)):
        actual = db.execute(query).fetchall()
        totals = [item[-2] for item in actual]
        require(len(actual) == len(rows), f"{name} count: got {totals}")
        for index, (got, want) in enumerate(zip(actual, rows, strict=True)):
            require(
                int(datetime.fromisoformat(got[-1]).timestamp() * 1000000) == want[2],
                f"{name} timestamp {index}",
            )
            for col, value in enumerate(want):
                require(
                    got[col] == value,
                    f"{name} event {index} column {col}: got totals {totals}",
                )


def checkpoints(db, pages, expected, gap, blocked):
    states = {}
    for (
        key,
        offset,
        n,
        device,
        inode,
        head,
        boundary,
        raw,
        path,
        size,
        count,
        h,
        b,
    ) in db.execute("""
        select file_key,byte_offset,next_record_index,p.source_device,p.source_inode,p.head_sha256,
        p.boundary_sha256,state_json,s.path,g.captured_size,g.record_count,g.head_sha256,g.boundary_sha256
        from parser_checkpoints p join ledger_sources s on s.source_key=p.file_key
        join ledger_generations g using(source_id) where status='trusted'"""):
        events = [event for event in expected if event.key == key]
        require(
            (offset, n, head, boundary) == (size, count, h, b), "checkpoint/generation"
        )
        require(n == len(events), "checkpoint count")
        if not blocked:
            candidates = [
                pages.root,
                pages.page,
                pages.mirror,
                *pages.active.glob(f"*{SIBLING}.jsonl"),
            ]
            source = next((p for p in candidates if str(p) == path), None)
            require(source is not None, "unexpected owner")
            if source.exists():
                stat = source.stat()
                require(
                    (int(device), int(inode), offset)
                    == (stat.st_dev, stat.st_ino, stat.st_size),
                    "checkpoint stat",
                )
                require(
                    hashlib.sha256(source.read_bytes()).hexdigest() == head == boundary,
                    "prefix proof",
                )
        state = json.loads(raw)
        last = events[-1]
        require(
            (state["current_turn_id"], state["current_model"])
            == (last.turn, last.model),
            "checkpoint attribution",
        )
        if key != THREAD:
            require(
                state["history_dependencies"]
                == [
                    {
                        "thread_id": THREAD,
                        "end_ordinal_exclusive": 3,
                        "end_byte_offset": len(pages.base),
                    }
                ],
                "dependency",
            )
            if gap:
                require(
                    state["history_boundary_digest"] is None
                    and state["history_gap_ordinal"] == last.second,
                    "unverified opening",
                )
            else:
                require(
                    len(state["history_boundary_digest"]) == 64
                    and state.get("history_gap_ordinal") is None,
                    "verified boundary",
                )
        baseline = 0 if key == THREAD else 120 if gap else 100
        totals = [x.amount for x in events]
        counters = tuple(state["previous_usage"][field] for field in COUNTERS)
        initial = {0: (0,) * 6, 100: DELTAS[100], 120: (84, 24, 12, 36, 12, 120)}[
            baseline
        ]
        require(
            counters
            == tuple(
                start + sum(DELTAS[t][i] for t in totals)
                for i, start in enumerate(initial)
            ),
            "high-water counter",
        )
        states[key] = (offset, inode, boundary, state["history_boundary_digest"])
    require(set(states) == {event.key for event in expected}, "checkpoint keys")
    return states


def inspect(profile, pages, expected, *, gap=False, blocked=False, pending=0):
    coverage = profile.coverage()
    with closing(sqlite3.connect(profile.db.as_uri() + "?mode=ro", uri=True)) as db:
        db.execute("begin")
        meta = contract(db)
        facts(db, pages, expected)
        states = checkpoints(db, pages, expected, gap, blocked or pending)
        runs = db.execute("""select run_id,outcome,files_parsed,source_bytes_read,stats_json
                             from capture_runs order by run_id""").fetchall()
        require(runs and all(row[1] == "success" for row in runs), "capture outcome")
        generations = db.execute("""select generation_id,source_key,status,record_count,
            (select count(*) from ledger_usage_events e where e.generation_id=g.generation_id)
            from ledger_generations g join ledger_sources using(source_id) order by generation_id""").fetchall()
        require(
            all(n == count for _, _, _, n, count in generations),
            "generation cardinality",
        )
        require(
            {key for _, key, status, _, _ in generations if status == "trusted"}
            == set(states),
            "trusted owners",
        )
        reasons = [
            r
            for (r,) in db.execute(
                "select stale_reason from ledger_sources where is_stale"
            )
        ]
        require(all(reasons), "unnamed incomplete source")
        inconsistent = (
            "stale append checkpoint: inconsistent stored generation" in reasons
        )
        require(
            coverage
            == [
                not (gap or blocked or pending),
                int(gap),
                int(gap or blocked),
                pending,
            ],
            f"coverage {coverage}; inconsistent={inconsistent}; verified={sum(e.amount for e in expected)}",
        )
        return Snapshot(
            int(meta["ledger_revision"]), runs, generations, states, reasons, meta
        )


@dataclass
class Snapshot:
    revision: int
    runs: list
    generations: list
    states: dict
    reasons: list
    meta: dict

    def trusted_page(self):
        return next(
            i
            for i, key, status, _, _ in self.generations
            if key == PAGE_KEY and status == "trusted"
        )

    def supersedes(self, prior, *, repaired=False):
        old = prior.trusted_page()
        require(
            self.trusted_page() != old and self.revision > prior.revision,
            "authority unchanged",
        )
        require(
            any(
                i == old and status == "superseded"
                for i, _, status, _, _ in self.generations
            ),
            "prior authority discarded",
        )
        if repaired:
            receipt = json.loads(self.meta[f"source-rebuild:{old}"])
            require(
                receipt["replacement_key"] == PAGE_KEY
                and receipt["history_boundary_digest"] == self.states[PAGE_KEY][3],
                "repair receipt binding",
            )
