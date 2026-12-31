"""Public synthetic response evidence for tests and packaged/browser acceptance."""
from datetime import UTC, datetime, timedelta
import json

from types import SimpleNamespace

AT = datetime(2026, 10, 8, 12, tzinfo=UTC)
TOKENS = SimpleNamespace(input_tokens=100, cached_input_tokens=20, cache_write_input_tokens=5,
                         uncached_input_tokens=80, ordinary_input_tokens=75, output_tokens=600,
                         reasoning_output_tokens=200, total_tokens=700)


def response(index=0, *, at=AT, seconds=2, model="gpt-6.1-sol", response_id=None):
    at += timedelta(seconds=index * 30)
    base = at.timestamp() * 1000
    usage = vars(TOKENS).copy()
    total = {k: v * (index + 1) for k, v in usage.items()}
    def row(kind, payload, offset=0):
        return {"type": kind, "timestamp": (at + timedelta(seconds=offset)).isoformat(), "payload": payload}
    return [
        row("turn_context", {"turn_id": f"turn-{index}", "model": model, "effort": "medium"}),
        row("event_msg", {"type": "item_completed", "turn_id": f"turn-{index}", "started_at_ms": base, "completed_at_ms": base + seconds * 500, "item": {"type": "Reasoning", "id": f"reason-{index}"}}, seconds / 2),
        row("event_msg", {"type": "item_completed", "turn_id": f"turn-{index}", "started_at_ms": base + seconds * 500, "completed_at_ms": base + seconds * 1000, "item": {"type": "AgentMessage", "id": f"answer-{index}"}}, seconds),
        row("response_item", {"type": "message", "role": "assistant", "content": [{"text": "SYNTHETIC SECRET NOT STORED"}]}, seconds),
        row("token_usage_record", {"response_id": response_id or f"response-{index}", "turn_id": f"turn-{index}", "usage": usage}, seconds),
        row("event_msg", {"type": "token_count", "info": {"total_token_usage": total, "last_token_usage": usage}}, seconds + .001),
    ]


def write_source(home, *, task="task", count=5, directory="sessions", seconds=2, at=AT, cwd="/synthetic/project"):
    path = home / directory / f"rollout-{task}.jsonl"
    path.parent.mkdir(parents=True, exist_ok=True)
    rows = [{"type": "session_meta", "timestamp": at.isoformat(), "payload": {"id": task, "cwd": cwd, "cli_version": "synthetic"}}]
    for i in range(count):
        rows.extend(response(i, at=at, seconds=seconds))
    path.write_text("".join(json.dumps(r) + "\n" for r in rows))
    return path


def append_rows(path, rows):
    with path.open("a") as stream:
        stream.write("".join(json.dumps(row) + "\n" for row in rows))


def chart_home(home, *, models=(("gpt-6-astra", 18), ("gpt-6.1-sol", 12), ("gpt-6-luna", 5))):
    """Three exact models, sparse dates, varied efforts and normal/small samples."""
    from verification.fixture import seed
    # Real desktop commands use the current 30-day window, not the frozen browser clock.
    today = datetime.now(UTC).replace(hour=12, minute=0, second=0, microsecond=0)
    for model, seconds in models:
        path = write_source(home, task=model, count=0, at=today - timedelta(days=8))
        index = 0
        for day in range(9):
            if day == 4:
                continue
            for i in range(20 if day < 7 else 8):
                rows = response(index, at=today - timedelta(days=8 - day, seconds=(index - i) * 30),
                                seconds=seconds + i % 3, model=model, response_id=f"{model}-{index}")
                rows[0]["payload"]["effort"] = "high" if i % 2 else "medium"
                append_rows(path, rows)
                index += 1
    seed("timing", home)
