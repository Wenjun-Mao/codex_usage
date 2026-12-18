"""Synthetic physical pages, with independently specified expected event streams."""

import json

THREAD = "10000000-0000-4000-8000-000000000001"
PAGE = "20000000-0000-4000-8000-000000000002"
SIBLING = "30000000-0000-4000-8000-000000000003"
FORK = "40000000-0000-4000-8000-000000000004"
SOL = "gpt-6.2-sol"
ASTRA = "gpt-6.3-astra"


def row(kind, ordinal, second, **payload):
    return (
        json.dumps(
            {
                "type": kind,
                "timestamp": f"2026-12-11T12:00:{second:02d}Z",
                "ordinal": ordinal,
                "payload": payload,
            }
        )
        + "\n"
    ).encode()


def context(ordinal, model, turn):
    return row("turn_context", ordinal, ordinal, model=model, turn_id=turn)


def counter(ordinal, total, *, at=None):
    scale, remainder = divmod(total, 10)
    if remainder:
        raise ValueError("fixture uses multiples of 10")
    usage = dict(
        input_tokens=7 * scale,
        cached_input_tokens=2 * scale,
        cache_write_input_tokens=scale,
        output_tokens=3 * scale,
        reasoning_output_tokens=scale,
        total_tokens=total,
    )
    return row(
        "event_msg",
        ordinal,
        at or ordinal,
        type="token_count",
        info={"total_token_usage": usage, "last_token_usage": usage},
    )


def replace(path, data):
    before = path.stat()
    other = path.with_suffix(".replacement")
    other.write_bytes(data)
    other.replace(path)
    if before.st_ino == path.stat().st_ino:
        raise AssertionError("not an inode replacement")


def append(path, data):
    with path.open("ab") as stream:
        stream.write(data)


def filename(logical, physical):
    suffix = "" if physical == logical else "_" + physical
    return f"rollout-2026-12-11T12-00-00-{logical}{suffix}.jsonl"


class Pages:
    def __init__(self, home):
        self.active = home / "sessions"
        self.archive = home / "archived_sessions"
        self.root = self.active / filename(THREAD, THREAD)
        self.page = self.active / filename(THREAD, PAGE)
        self.mirror = self.archive / self.page.name
        self.cwd = home.parent / "synthetic-project"
        self.cwd.mkdir()
        self.base = self.header() + context(1, SOL, "origin") + counter(2, 100)
        self.early = context(4, SOL, "early") + counter(5, 120) + counter(6, 150)
        self.initial = self.header(continuation=True) + self.early
        self.late = (
            context(7, ASTRA, "late")
            + counter(8, 180)
            + counter(9, 180)
            + counter(10, 240)
        )

    def header(self, *, continuation=False, child=False):
        meta = dict(
            id=FORK if child else THREAD,
            cwd=str(self.cwd),
            history_mode="paginated",
            timestamp="2026-12-11T12:00:00Z",
        )
        if continuation:
            meta["history_base"] = dict(
                thread_id=THREAD,
                end_ordinal_exclusive=3,
                end_byte_offset=len(self.base),
            )
        if child:
            meta.update(
                forked_from_id=THREAD,
                source={
                    "subagent": {
                        "thread_spawn": {"parent_thread_id": THREAD, "depth": 1}
                    }
                },
            )
        return row("session_meta", 3 if continuation else 0, 0, **meta)

    def start(self, *, gap=False):
        self.root.write_bytes(self.base)
        self.page.write_bytes(self.initial)
        if gap:
            self.root.unlink()
