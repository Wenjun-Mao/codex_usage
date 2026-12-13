"""Public collector status and versioned feature declarations."""
from __future__ import annotations

import os
from pathlib import Path

from codex_usage.agent_paths import ledger_database_path
from codex_usage.agent_protocol import ACCOUNTING_CAPABILITY, AgentDescriptor
from codex_usage.dashboard_preparation_tracking import token
from codex_usage.ledger_queries import query_ledger_status
from codex_usage.ledger_schema import open_ledger
from codex_usage.report_presentation_scope import presentation_scope


def runtime_status_payload(
    codex_home: Path,
    descriptor: AgentDescriptor,
    *,
    capture_running: bool,
    next_capture_seconds: float | None,
    dirty_paths: int,
    report_clock: tuple | None = None,
) -> dict[str, object]:
    with open_ledger(ledger_database_path(codex_home), read_only=True) as connection:
        connection.execute("begin")
        status = query_ledger_status(connection, now=report_clock[0] if report_clock else None).to_dict()
        dependency = token(connection) if report_clock is not None else None
    if dependency is not None:
        status["report_scope"] = presentation_scope(*report_clock, dependency[0])
    status.update(
        {
            "agent_pid": os.getpid(),
            "api_version": descriptor.api_version,
            "codex_home": str(codex_home),
            "capture_running": capture_running,
            "next_capture_seconds": next_capture_seconds,
            "dirty_paths": dirty_paths,
            "capabilities": [
                ACCOUNTING_CAPABILITY,
                "custom-report-range",
                "agent-activity",
                "image-generation-accounting",
                "observed-output-speed-v1",
                "usage-allowance-breakdown-v1",
                "on-demand-allowance-history-v1",
                "plan-allowance",
                "private-companion-v1",
            ],
        }
    )
    return status
