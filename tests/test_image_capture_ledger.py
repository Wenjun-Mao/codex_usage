from __future__ import annotations

import json
import sqlite3
from pathlib import Path

from image_capture_test_support import (
    image_call as _image_call,
    image_failure as _image_failure,
    image_result as _image_result,
    session_meta as _session_meta,
    token_count as _token_count,
    turn_context as _turn_context,
)

from codex_usage.agent_capture import capture_once
from codex_usage.agent_paths import ledger_database_path
from codex_usage.image_models import ImageOutcome
from codex_usage.ledger_migration import LegacyCacheCandidate, migrate_legacy_caches
from codex_usage.ledger_migration_source import legacy_cache_digest
from codex_usage.ledger_queries import load_ledger_image_operations, load_ledger_records
from codex_usage.ledger_schema import open_ledger
from codex_usage.parser import parse_session_generation
from codex_usage.session_cache import CACHE_DB_NAME, load_cached_session_data
from codex_usage.session_parser_models import parser_state_to_json


def test_large_base64_tool_rows_are_drained_without_becoming_ledger_content(
    tmp_path: Path,
) -> None:
    path = tmp_path / "large.jsonl"
    content = "a" * 2_000_000
    rows = [
        _session_meta("task-large"),
        _turn_context(),
        {
            "timestamp": "2026-09-12T10:00:02Z",
            "type": "response_item",
            "payload": {
                "type": "function_call",
                "name": "image_gen",
                "call_id": "call-large",
                "arguments": json.dumps(
                    {
                        "model": "gpt-image-2",
                        "prompt": "private",
                        "input_image": content,
                    }
                ),
            },
        },
        {
            "timestamp": "2026-09-12T10:00:03Z",
            "type": "response_item",
            "payload": {
                "type": "function_call_output",
                "call_id": "call-large",
                "output": json.dumps({"data": [{"b64_json": content}]}),
            },
        },
    ]
    path.write_text("".join(f"{json.dumps(row)}\n" for row in rows), encoding="utf-8")

    parsed = parse_session_generation(path)

    assert [operation.outcome for operation in parsed.image_operations] == [
        ImageOutcome.ATTEMPTED,
        ImageOutcome.SUCCEEDED,
    ]
    assert parsed.bytes_read < path.stat().st_size * 2
    state = parser_state_to_json(parsed.checkpoint.state)
    assert content not in state
    assert "private" not in state


def test_mapping_result_preserves_an_explicit_zero_output_count(tmp_path: Path) -> None:
    path = tmp_path / "mapping-result.jsonl"
    rows = [
        _session_meta("task-mapping"),
        _turn_context(),
        _image_call("call-mapping", "secret"),
        {
            "timestamp": "2026-09-12T10:00:03Z",
            "type": "response_item",
            "payload": {
                "type": "function_call_output",
                "call_id": "call-mapping",
                "output": {"output_count": 0, "n": 2, "status": "succeeded"},
            },
        },
    ]
    path.write_text("".join(f"{json.dumps(row)}\n" for row in rows), encoding="utf-8")

    parsed = parse_session_generation(path)

    assert [(item.outcome, item.output_count) for item in parsed.image_operations] == [
        (ImageOutcome.ATTEMPTED, 0),
        (ImageOutcome.SUCCEEDED, 0),
    ]


def test_large_escaped_error_result_settles_a_pending_image_call(
    tmp_path: Path,
) -> None:
    path = tmp_path / "large-error.jsonl"
    detail = "a" * 2_000_000
    rows = [
        _session_meta("task-large-error"),
        _turn_context(),
        _image_call("call-large-error", "secret"),
        {
            "timestamp": "2026-09-12T10:00:03Z",
            "type": "response_item",
            "payload": {
                "type": "function_call_output",
                "call_id": "call-large-error",
                "output": json.dumps({"error": "generation failed", "detail": detail}),
            },
        },
    ]
    path.write_text("".join(f"{json.dumps(row)}\n" for row in rows), encoding="utf-8")

    parsed = parse_session_generation(path)

    assert [item.outcome for item in parsed.image_operations] == [
        ImageOutcome.ATTEMPTED,
        ImageOutcome.FAILED,
    ]


def test_targeted_legacy_backfill_recovers_image_operations(tmp_path: Path) -> None:
    sessions = tmp_path / "legacy" / "sessions" / "2026" / "09" / "12"
    sessions.mkdir(parents=True)
    session_path = sessions / "rollout-task-backfill.jsonl"
    session_path.write_text(
        "".join(
            f"{json.dumps(row)}\n"
            for row in (
                _session_meta("task-backfill"),
                _turn_context(),
                _image_call("call-backfill", "never-retain"),
                _image_result("call-backfill", count=2),
            )
        ),
        encoding="utf-8",
    )
    cache_dir = tmp_path / "legacy" / "cache"
    load_cached_session_data(
        [sessions.parents[2]],
        cache_dir=cache_dir,
        auto_transitions=False,
        max_workers=1,
    )
    cache = cache_dir / CACHE_DB_NAME
    ledger = tmp_path / "ledger.sqlite3"
    with open_ledger(ledger):
        pass

    result = migrate_legacy_caches(
        ledger,
        (LegacyCacheCandidate(cache, legacy_cache_digest(cache), "targeted"),),
    )

    assert result["imported_caches"] == 1
    with sqlite3.connect(ledger) as connection:
        assert connection.execute(
            "select tool_call_id, outcome, output_count from ledger_image_events"
        ).fetchall() == [("call-backfill", "succeeded", 2)]


def test_capture_persists_only_image_metadata_and_updates_retry_in_place(
    tmp_path: Path,
) -> None:
    home = tmp_path / ".codex"
    directory = home / "sessions" / "2026" / "09" / "12"
    directory.mkdir(parents=True)
    path = directory / "rollout-task-image.jsonl"
    secret = "private-prompt-text"
    rows = [
        _session_meta("task-image"),
        _turn_context(),
        _image_call("call-1", secret),
        _image_result("call-1", count=1),
    ]
    path.write_text("".join(f"{json.dumps(row)}\n" for row in rows), encoding="utf-8")

    result = capture_once(home, request_kind="manual", max_workers=1)
    ledger = ledger_database_path(home)

    assert result.outcome == "success"
    with sqlite3.connect(ledger) as connection:
        row = connection.execute(
            "select tool_call_id, outcome, output_count, evidence_json, usage_json from ledger_image_events"
        ).fetchone()
        cache_row = connection.execute(
            "select evidence_json, usage_json from image_operations"
        ).fetchone()
        dump = " ".join(str(value) for value in (*row, *cache_row))
    assert row[:3] == ("call-1", "succeeded", 1)
    assert secret not in dump
    operations = load_ledger_image_operations(ledger)
    assert [(item.tool_call_id, item.output_count) for item in operations] == [
        ("call-1", 1)
    ]

    with path.open("a", encoding="utf-8") as handle:
        handle.write(json.dumps(_image_call("call-2", "failed-secret")) + "\n")
        handle.write(json.dumps(_image_failure("call-2")) + "\n")
        handle.write(json.dumps(_image_call("call-3", "retry-secret")) + "\n")
        handle.write(json.dumps(_image_result("call-3", count=3)) + "\n")
    assert (
        capture_once(home, request_kind="scheduled", max_workers=1).outcome == "success"
    )
    with sqlite3.connect(ledger) as connection:
        rows = connection.execute(
            "select tool_call_id, outcome, output_count from ledger_image_events order by tool_call_id"
        ).fetchall()
    assert rows == [
        ("call-1", "succeeded", 1),
        ("call-2", "failed", 0),
        ("call-3", "succeeded", 3),
    ]


def test_image_capture_keeps_language_ledger_rows_unchanged(tmp_path: Path) -> None:
    home = tmp_path / ".codex"
    directory = home / "sessions" / "2026" / "09" / "12"
    directory.mkdir(parents=True)
    path = directory / "rollout-task-language.jsonl"
    rows = [
        _session_meta("task-language"),
        _turn_context(),
        _token_count(125),
        _image_call("call-language", "secret"),
        _image_result("call-language", count=1),
    ]
    path.write_text("".join(f"{json.dumps(row)}\n" for row in rows), encoding="utf-8")

    assert capture_once(home, request_kind="manual", max_workers=1).outcome == "success"
    ledger = ledger_database_path(home)

    assert [record.usage.to_dict() for record in load_ledger_records(ledger)] == [
        {
            "input_tokens": 125,
            "cached_input_tokens": 0,
            "cache_write_input_tokens": 0,
            "uncached_input_tokens": 125,
            "ordinary_input_tokens": 125,
            "output_tokens": 0,
            "reasoning_output_tokens": 0,
            "total_tokens": 125,
        }
    ]
    assert [
        (operation.tool_call_id, operation.usage.image_output_tokens)
        for operation in load_ledger_image_operations(ledger)
    ] == [("call-language", 20)]
