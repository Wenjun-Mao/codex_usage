"""Public synthetic usage/capture evidence; never probes a real account."""
from datetime import timedelta
import json

from verification.fixture import seed


def breakdown_home(home, *, now):
    projects, days = 13, 12
    sessions = home / "sessions"
    sessions.mkdir(parents=True, exist_ok=True)
    models = ("gpt-6.1-sol", "gpt-6-luna", "codex-auto-review", "unknown-synthetic")
    for p in range(projects):
        rows = [{"type": "session_meta", "timestamp": (now - timedelta(days=days-1)).isoformat(),
                 "payload": {"id": f"synthetic-{p}", "cwd": f"/synthetic/project-{p:02d}"}}]
        cumulative = {"input_tokens": 0, "cached_input_tokens": 0, "output_tokens": 0, "total_tokens": 0}
        for day in reversed(range(days)):
            for hour in (1, 6, 11):
                for i, model in enumerate(models):
                    at = now.replace(hour=hour, minute=i + 1) - timedelta(days=day)
                    rows.append({"type": "turn_context", "timestamp": at.isoformat(), "payload": {"model": model}})
                    tokens = (projects - p) * (i + 1) * 100
                    usage = {"input_tokens": tokens, "cached_input_tokens": tokens // 2,
                             "output_tokens": tokens, "total_tokens": tokens * 2}
                    for key, value in usage.items():
                        cumulative[key] += value
                    rows.append({"type": "event_msg", "timestamp": at.isoformat(), "payload": {
                        "type": "token_count", "info": {"last_token_usage": usage,
                        "total_token_usage": dict(cumulative)}}})
        (sessions / f"rollout-synthetic-{p}.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows))
    seed("desktop", home, now.isoformat())
