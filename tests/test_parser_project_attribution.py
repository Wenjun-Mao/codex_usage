from __future__ import annotations

import json
from pathlib import Path

from parser_test_support import (
    session_meta,
    token,
    turn_context,
    usage,
    write_session,
)

from codex_usage.parser import (
    parse_session_file,
)


def test_project_alias_env_no_longer_rewrites_project_identity(
    monkeypatch, tmp_path: Path
) -> None:
    monkeypatch.setenv(
        "CODEX_USAGE_PROJECT_ALIASES",
        json.dumps(
            {
                "https://github.com/example/signoz-stack.git":
                    "https://github.com/example/ops-board.git"
            }
        ),
    )
    path = write_session(
        tmp_path / "session",
        [
            session_meta(
                cwd="D:\\Projects\\signoz-stack",
                repo="https://github.com/example/signoz-stack.git",
            ),
            turn_context(model="gpt-5.5"),
            token("2026-04-29T10:00:00Z", usage(total=100)),
        ],
    )

    record = parse_session_file(path)[0]

    assert record.project_key == "https://github.com/example/signoz-stack"
    assert "https://github.com/example/ops-board" not in record.project_aliases
    assert "d:/projects/signoz-stack" in record.project_aliases
