"""Offline observations of release progress. Never publication proof."""
from datetime import UTC, datetime
import json
from math import isfinite
from pathlib import Path
import re

from .policy import GATES, JOBS, ROOT, TARGETS, fingerprint, require
from .runtime_proof import runtime_targets


WORKFLOWS = ("qualification", "dry-run", "promotion")
RUNTIME_STEPS = {"core": "Restore or build pinned official SQLite test runtime",
    "package-darwin-arm64": "Restore or build pinned macOS package runtime"}


def _read(directory, name, *, optional_clock=False):
    path = directory / name
    require(path.resolve() == path, "Symlinked evidence")
    if not path.exists():
        return {}
    try:
        require(path.is_file(), "Expected a regular evidence file")
        data = json.loads(path.read_bytes())
        require(isinstance(data, dict), "Malformed evidence")
        return data
    except (OSError, ValueError):
        if optional_clock:
            return {}
        raise


def _time(value, *, utc_only=False):
    if not isinstance(value, str):
        return None
    try:
        result = datetime.fromisoformat(value)
        if result.tzinfo is not None and not (utc_only and result.utcoffset()):
            return result.astimezone(UTC)
    except (ValueError, OverflowError):
        pass
    return None


def _stamp(value):
    return value.isoformat().replace("+00:00", "Z") if value else None


def _elapsed(start, end):
    if start and end and start <= end:
        return round((end - start).total_seconds(), 3)
    return None


def _duration(value):
    if type(value) in (float, int) and isfinite(value) and value >= 0:
        return value
    return None


def _observations(rows):
    # A resume may observe the same run several times. Retain the first
    # completion, or the last interruption if no completion was recorded.
    observations = {}
    for row in rows:
        phase = row["phase"]
        if phase in observations and observations[phase][0] == "completed":
            continue
        start, end = _time(row.get("started_at")), _time(row.get("completed_at"))
        status = row.get("status")
        if status in ("completed", "interrupted-or-failed") and start and end and start <= end:
            observations[phase] = status, start, end
        else:
            observations[phase] = "partial", None, None
    return observations


def _workflow(name, observations, operation, timing):
    status, _, end = observations.get(name + "-observation", ("unobserved", None, None))
    intent = _time(operation.get("created_at"))
    result = {}
    for key in ("run", "attempt"):
        value = operation.get(key, timing.get(key))
        require(timing.get(key, value) == value, "Mismatched workflow timing")
        result[key] = value if type(value) is int and value > 0 else None
    return {**result, "observation": status, "intent_at": _stamp(intent),
        "observed_at": _stamp(end), "intent_to_observed_seconds": _elapsed(intent, end),
        "wall_seconds": _duration(timing.get("wall_seconds")),
        "runner_seconds": _duration(timing.get("concurrent_runner_seconds"))}


def _fanout(jobs):
    # The five visual jobs share three slots. A long queue matters even if
    # that suite does little execution. Older records lack a common clock.
    gates = [gate for gate in GATES if gate != "metadata"]
    visuals = [gate for gate in gates if gate.startswith("visual-")]
    finish, duration = {}, {}
    for gate in gates:
        job = jobs.get(gate, {})
        if not job:
            continue
        offset = job["finish_offset_seconds"]
        if offset is not None and job["succeeded"]:
            finish[gate] = offset
        wait, work = job["wait_seconds"], job["execution_seconds"]
        if gate in visuals and wait is not None and work is not None:
            duration[gate] = wait + work

    def leaders(samples, expected):
        if len(samples) != len(expected):
            return []
        latest = max(samples.values())
        return [gate for gate in expected if samples[gate] == latest]

    return {"last_finished": leaders(finish, gates), "longest_visual": leaders(duration, visuals)}


def _qualification(directory, candidate, workflow, timing):
    # Legacy timings describe the entire preparation step; they cannot tell
    # whether a compiled runtime was actually used.
    rows = timing.get("jobs", [])
    jobs = {row["job"]: row for row in rows if row.get("job") in JOBS.values()}
    runtime = _read(directory, "inspection/runtime-timing.json", optional_clock=True)
    pair = runtime.get("runtime_preparation", {})
    targets = runtime_targets(candidate["version"])
    if runtime:
        qualified = _read(directory, "inspection/qualified.json")
        manifest = qualified.get("manifest", {})
        require(qualified.get("qualification_run") == workflow["run"]
            and qualified.get("qualification_attempt") == workflow["attempt"]
            and runtime.get("schema") == 1 and runtime.get("run") == workflow["run"]
            and runtime.get("attempt") == workflow["attempt"]
            and runtime.get("manifest_sha256") == qualified["manifest_sha256"]
            and qualified.get("manifest_sha256") == fingerprint(manifest)
            and qualified.get("source") == manifest.get("source")
            and all(qualified["source"].get(k) == v for k, v in candidate.items())
            and set(pair) == set(targets.values()), "Mismatched runtime inspection")
    runtimes = {}
    for gate, target in targets.items():
        steps = jobs.get(JOBS[gate], {}).get("steps", [])
        intervals = [s.get("seconds") for s in steps if s.get("name") == RUNTIME_STEPS[gate]]
        entry = pair.get(target, {})
        mode = entry.get("mode")
        if pair:
            require(entry.get("target") == target and mode in ("restored", "built"),
                "Unknown runtime preparation mode")
            if mode == "built" and entry.get("reason") != "unconfigured":
                mode = "fallback"
        runtimes[target] = {"mode": mode, "preparation_seconds": _duration(entry.get("seconds")),
            "step_seconds": _duration(intervals[0]) if len(intervals) == 1 else None}
    details = {gate: {
        "wait_seconds": _duration(jobs[name].get("eligibility_wait_seconds")),
        "execution_seconds": _duration(jobs[name].get("execution_seconds")),
        "finish_offset_seconds": _duration(jobs[name].get("finish_offset_seconds")),
        "succeeded": jobs[name].get("conclusion") == "success",
        "failed": jobs[name].get("conclusion") == "failure" if jobs[name].get("conclusion") else None,
    } for gate, name in JOBS.items() if name in jobs}
    return {"runtimes": runtimes, "jobs": details, "fanout": _fanout(details)}


def _public(directory, candidate, observations, phases):
    status, start, end = observations.get("public-verification", ("unobserved", None, None))
    if status != "completed":
        start = end = None
    verification = _read(directory, "public/verification.json")
    receipt = _read(directory, "receipt.json")
    first = next((r for r in phases
        if r["phase"] == "public-verification" and r.get("status") == "completed"), {})
    saved = first.get("verification")
    timing = saved or _read(directory, "public/verification-timing.json", optional_clock=True)
    if not saved and timing.get("downloadsCompletedAt") != verification.get("verifiedAt"):
        timing = {}
    if verification:
        require(verification.get("version") == candidate["version"]
            and verification.get("commit") == candidate["sha"], "Mismatched public observation")
        targets = verification.get("targets", [])
        if (len(targets) != len(TARGETS) or {r["target"] for r in targets} != set(TARGETS)
                or not all(r.get("qualifiedArtifactEqual") is True and r.get("catalogHashEqual") is True
                    for r in targets)):
            start = end = None

    # Only legacy verifiers stamped verifiedAt before downloading. A newer
    # verification without its timing split cannot reconstruct that instant.
    ready = None
    anchors = () if saved or first.get("verified_after_downloads") else (
        receipt.get("verified_at"), verification.get("verifiedAt"))
    for anchor in anchors:
        instant = _time(anchor)
        if start and instant and start <= instant <= end:
            ready = instant
            break

    poll = downloads = requests = None
    if timing and start:
        observed = [_time(timing.get(k), utc_only=True) for k in
            ("catalogStartedAt", "catalogReadyAt", "downloadsCompletedAt")]
        count = timing.get("catalogRequests")
        if (type(timing.get("schema")) is int and timing["schema"] == 1
                and timing.get("version") == candidate["version"]
                and type(count) is int and count > 0 and all(observed)
                and start <= observed[0] <= observed[1] <= observed[2] <= end):
            poll, ready, downloads = observed
            requests = count

    return {"started_at": _stamp(start), "completed_at": _stamp(end),
        "wall_seconds": _elapsed(start, end), "catalog_started_at": _stamp(poll),
        "catalog_ready_at": _stamp(ready), "downloads_completed_at": _stamp(downloads),
        "catalog_requests": requests, "catalog_wait_seconds": _elapsed(poll, ready),
        "download_and_check_seconds": _elapsed(ready, downloads),
        "catalog_to_completion_seconds": _elapsed(ready, end)}


def _candidate(directory):
    process = _read(directory, "process.json")
    require(process.get("schema") == 1, "Missing or unsupported process")
    identity = process["candidate"]
    require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", identity["version"])
        and re.fullmatch(r"[0-9a-f]{40}", identity["sha"]), "Invalid identity")
    summary = _read(directory, "timings.json")
    require(summary.get("candidate", identity) == identity, "Mismatched timings")
    # timings.json is a snapshot, not additional work.
    rows = process.get("timings", summary.get("phases", []))
    timings = process.get("workflows", summary.get("workflows", {}))
    operations = process.get("operations", {})
    observations = _observations(rows)
    workflows = {name: _workflow(name, observations, operations.get(name, {}), timings.get(name, {}))
        for name in WORKFLOWS}
    detail = _qualification(directory, identity, workflows["qualification"], timings.get("qualification", {}))
    inspections = [_elapsed(_time(r.get("started_at")), _time(r.get("completed_at"))) for r in rows
        if r["phase"] in ("independent-inspection", "qualification-inspection")]
    preflight = next((_time(r.get("started_at")) for r in rows if r.get("phase") == "local-preflight"), None)
    public = _public(directory, identity, observations, rows)
    outcome = "partial"
    if public["completed_at"]:
        outcome = "public-checks-completed"
    elif any(status == "interrupted-or-failed" for status, _, _ in observations.values()):
        outcome = "interrupted-or-failed"
    elif "promotion" not in operations and workflows["qualification"]["observation"] == "completed":
        selected = {key: workflows["qualification"][key] for key in ("run", "attempt")}
        checked = observations.get("qualification-inspection", (None,))[0] == "completed"
        if checked and all(selected.values()):
            if ("dry-run" not in operations and process.get("status") == "qualified-not-published"):
                outcome = "qualified-not-published"
            elif (process.get("status") == "dry-run-complete-not-published" and process.get("selected") == selected
                    and workflows["dry-run"]["observation"] == "completed"):
                outcome = "dry-run-complete-not-published"
    return {"version": identity["version"], "source": identity["sha"][:12], "outcome": outcome,
        "qualification_detail": detail, "inspection_seconds": inspections,
        "preflight_started_at": _stamp(preflight), "workflows": workflows, "public": public}


def build_timeline(directories, *, approved_at=None):
    """Read oldest to newest; use only the last candidate for final delivery."""
    approval = _time(approved_at)
    require(approved_at is None or approval, "Approval must be an ISO timestamp with an offset")
    output = ROOT / "output"
    candidates = []
    seen = set()
    for index, path in enumerate(directories, 1):
        try:
            directory = Path(path).resolve(strict=True)
            require(directory.is_dir() and output in directory.parents and directory not in seen,
                "Expected a distinct directory under output/")
            seen.add(directory)
            candidates.append(_candidate(directory))
        except (OSError, ValueError, TypeError, KeyError, AttributeError, OverflowError, RecursionError):
            raise ValueError(f"Candidate {index}: expected distinct, readable process evidence under output/") from None
    require(candidates, "Supply at least one process directory")
    final = candidates[-1]
    require(all(c["version"] == final["version"] for c in candidates), "Mixed release versions")
    qualifications = [c["workflows"]["qualification"] for c in candidates]
    intents = [_time(q["intent_at"]) for q in qualifications]
    known = [t for t in intents if t]
    require(known == sorted(known), "Supply candidates oldest first")
    qualification = qualifications[-1]
    qualified = _time(qualification["observed_at"]) if qualification["observation"] == "completed" else None
    end = _time(final["public"]["completed_at"])
    preflight = _time(candidates[0]["preflight_started_at"])
    require(not (approval and end and approval > end), "Approval follows completion")
    return {"schema": 1, "purpose": "timing-only", "version": final["version"], "candidates": candidates,
        "journey": {"approved_at": _stamp(approval), "first_intent_at": _stamp(intents[0]),
            "final_intent_at": _stamp(intents[-1]), "public_checks_completed_at": _stamp(end),
            "first_intent_to_qualification_observed_seconds": _elapsed(intents[0], qualified),
            "first_preflight_to_public_checks_seconds": _elapsed(preflight, end),
            "first_intent_to_public_checks_seconds": _elapsed(intents[0], end),
            "final_intent_to_public_checks_seconds": _elapsed(intents[-1], end),
            "approval_to_public_checks_seconds": _elapsed(approval, end)}}
