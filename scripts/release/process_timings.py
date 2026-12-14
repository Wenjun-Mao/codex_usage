"""Wall and runner intervals kept distinct for observed workflow progress."""
from datetime import datetime

from .policy import require


def elapsed(start, end):
    result = (datetime.fromisoformat(end) - datetime.fromisoformat(start)).total_seconds()
    require(result >= 0, "Reversed workflow timestamps")
    return result


def _optional_elapsed(start, end):
    try:
        return elapsed(start, end)
    except (TypeError, ValueError, OverflowError):
        return None


def workflow_timing(run, jobs):
    # A failed run can have cancelled siblings with no start time, or no
    # accessible jobs at all. Keep the independent wall clock in either case.
    interval = elapsed if run.get("conclusion") in (None, "success") else _optional_elapsed
    result = {"run": run["id"], "attempt": run["run_attempt"], "conclusion": run.get("conclusion"),
        "wall_seconds": interval(run.get("created_at"), run.get("updated_at"))}
    if jobs is None:
        return result
    rows = []
    for job in jobs:
        if job.get("conclusion") == "skipped":
            continue
        require(job.get("status") == "completed", "Incomplete workflow timing")
        rows.append({"job": job["name"], "conclusion": job.get("conclusion"),
            "eligibility_wait_seconds": interval(job.get("created_at"), job.get("started_at")),
            "execution_seconds": interval(job.get("started_at"), job.get("completed_at")),
            "finish_offset_seconds": _optional_elapsed(run.get("created_at"), job.get("completed_at")),
            "steps": [{"name": s["name"], "seconds": interval(s.get("started_at"), s.get("completed_at"))}
                for s in job.get("steps", []) if s.get("conclusion") != "skipped"]})
    work = [r["execution_seconds"] for r in rows]
    return {**result, "concurrent_runner_seconds": sum(work) if work and None not in work else None, "jobs": rows}


def comparison(timings):
    lines = ["| Workflow | Observed Wall | Baseline 2.12.5 |", "| --- | ---: | ---: |"]
    for name, data in timings.items():
        baseline = "739s (two slots)" if name == "qualification" else "168s" if name == "promotion" else "29s"
        label = name if data.get("conclusion") in (None, "success") else name + " (unsuccessful)"
        wall = "unknown" if data.get("wall_seconds") is None else f"{data['wall_seconds']:.1f}s"
        lines.append(f"| {label} | {wall} | {baseline} |")
    return "\n".join(lines) + "\n"
