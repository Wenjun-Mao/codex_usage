from __future__ import annotations

import json
from pathlib import Path

import pytest

import codex_usage.parser as parser_module
import codex_usage.session_parser_events as parser_events
from codex_usage.parser import parse_session_file


def _token_count() -> dict[str, object]:
    return {
        "timestamp": "2026-07-31T12:00:03Z",
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": {
                "total_token_usage": {
                    "input_tokens": 80,
                    "cached_input_tokens": 20,
                    "output_tokens": 20,
                    "total_tokens": 100,
                }
            },
        },
    }


def test_parser_uses_buffered_binary_io(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    path = tmp_path / "buffered.jsonl"
    path.write_text(json.dumps(_token_count()) + "\n", encoding="utf-8")
    original_open = Path.open
    observed_buffering: list[int] = []

    def tracking_open(candidate: Path, *args: object, **kwargs: object):
        if candidate == path and args == ("rb",):
            observed_buffering.append(int(kwargs.get("buffering", -1)))
        return original_open(candidate, *args, **kwargs)

    monkeypatch.setattr(Path, "open", tracking_open)

    parse_session_file(path)

    assert observed_buffering == [parser_module.SESSION_READ_BUFFER_BYTES]
    assert observed_buffering[0] > 0


def test_parser_decodes_only_relevant_candidate_lines(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    path = tmp_path / "session.jsonl"
    relevant = [
        {"timestamp": "2026-07-31T12:00:00Z", "type": "session_meta", "payload": {"id": "session", "cwd": "/repo/demo"}},
        {"timestamp": "2026-07-31T12:00:01Z", "type": "turn_context", "payload": {"model": "gpt-5.6-sol", "collaboration_mode": {"mode": "default"}}},
        {"timestamp": "2026-07-31T12:00:01Z", "type": "inter_agent_communication_metadata", "payload": {}},
        {"timestamp": "2026-07-31T12:00:02Z", "type": "event_msg", "payload": {"type": "task_started", "turn_id": "turn-1", "collaboration_mode_kind": "default"}},
        _token_count(),
    ]
    lines = [
        json.dumps(relevant[0], separators=(",", ":")),
        json.dumps(
            {
                "type": "response_item",
                "payload": {"type": "message", "text": "x" * 2_000_000},
            }
        ),
        json.dumps(relevant[1], indent=2).replace("\n", " "),
        json.dumps(relevant[2]),
        json.dumps(relevant[3]),
        json.dumps(relevant[4]),
        '{"type":"turn_context", malformed',
        json.dumps({"type": "response_item", "payload": {"token_count": "user content, not an event type"}}),
    ]
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    original_loads = parser_events.json.loads
    decoded: list[str] = []

    def counting_loads(value: str) -> object:
        decoded.append(value)
        return original_loads(value)

    monkeypatch.setattr(parser_events.json, "loads", counting_loads)
    records = parse_session_file(path)

    assert len(decoded) == 7
    assert len(records) == 1
    assert records[0].usage.total_tokens == 100
    assert records[0].model == "gpt-5.6-sol"
    assert records[0].turn_id == "turn-1"
    assert records[0].collaboration_mode == "default"
