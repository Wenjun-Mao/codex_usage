"""Offline boundary for release coordinator operations. No external git, gh, or publisher."""
from hashlib import sha256
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest.mock import patch

from filelock import Timeout
from release import policy, process_preflight, process_receipts, process_runs, process_state, process_tag

CANDIDATE = {"repository": policy.REPOSITORY, "sha": "a" * 40, "version": "2.12.6", "contract": "b" * 64}


def qualified():
    source = {**CANDIDATE, "probe": False}
    packages = {target: {"sha256": sha256(target.encode()).hexdigest(), "bytes": len(target)} for target in policy.TARGETS}
    manifest = {"source": source, "packages": packages}
    return {"schema": 1, "status": "qualified-not-published", "source": source,
        "manifest": manifest, "manifest_sha256": policy.fingerprint(manifest),
        "qualification_run": 100, "qualification_attempt": 1, "timing_disposition": "hosted-webkit-observed"}


def write_public(directory, *, publication=102):
    directory.mkdir(parents=True, exist_ok=True)
    q = {**qualified(), "status": "validated-for-publication", "tag": "v2.12.6",
        "promotion": {"run": publication, "attempt": 1, "sha": CANDIDATE["sha"],
            "ref": "refs/tags/v2.12.6", "publisher_sha": CANDIDATE["sha"]}}
    targets = []
    for target in policy.TARGETS:
        (directory / f"official-{target}.vsix").write_bytes(target.encode())
        targets.append({"target": target, **q["manifest"]["packages"][target],
            "qualifiedArtifactEqual": True, "catalogHashEqual": True})
    public = {"schema": 1, "version": "2.12.6", "tag": "v2.12.6", "commit": CANDIDATE["sha"],
        "verifiedAt": "2026-10-18T01:33:18Z", "qualificationRun": 100, "qualificationAttempt": 1,
        "promotionRun": publication, "promotionAttempt": 1, "targets": targets}
    for name, data in {"qualified.json": q, "verification.json": public,
        "publisher-proof.json": {"promotion": q["promotion"], "prior_intents": dict.fromkeys(policy.TARGETS, True)}}.items():
        (directory / name).write_bytes(policy.canonical(data))
    return public, q


def receipt(work, request):
    public, q = write_public(work)
    publisher = json.loads((work / "publisher-proof.json").read_bytes())
    public.update(request.get("verification", {}))
    q.update(request.get("qualification", {}))
    publisher.update(request.get("publisher", {}))
    if target := request.get("alter"):
        policy.require(target in policy.TARGETS, "Foreign target")
        (work / f"official-{target}.vsix").write_bytes(b"other")
    for path, data in [("qualified", q), ("publisher-proof", publisher), ("verification", public)]:
        (work / f"{path}.json").write_bytes(policy.canonical(data))
    public, q = process_receipts.checked_public(work, CANDIDATE)
    return process_receipts.receipt_text(public, q, {"id": 101, "run_attempt": 1})


def publication(work, request):
    fields = {"dry_run": "false", "qualification_run": "100", "qualification_attempt": "1"}
    calls, retained, outcomes = [], [], []
    remote = SimpleNamespace(prefix="fixture", pages=lambda *_: request.get("prior", []))
    for move in request["steps"]:
        directory = work / "output" / ("second" if move.get("other") else "first")
        progress = process_state.Progress(directory, {**CANDIDATE, **move.get("candidate", {})})
        name = move.get("name", "promotion")

        def lost(args, **kwargs):
            calls.append(args[:3])
            persisted = json.loads(progress.shared.read_bytes())["operations"]
            retained.append(persisted.get(name) == progress.data["operations"][name])
            if args[1] != "tag":
                raise TimeoutError()

        if move.get("tamper"):
            data = json.loads(progress.path.read_bytes())
            data["operations"][name]["request_id"] = "altered"
            process_state.atomic_json(progress.path, data)
        try:
            with progress.locked(), progress.phase(name):
                if name == "tag":
                    with patch.object(process_tag, "git", return_value=""), patch.object(
                            process_tag, "remote_tag", return_value=move.get("remote")):
                        result = process_tag.ensure_tag(progress, remote, allow=True, run_command=lost)
                elif name == "overlap":
                    with process_state.Progress(directory, CANDIDATE).locked():
                        result = "overlap"
                else:
                    result = process_runs.dispatch(progress, remote, name, workflow=policy.PROMOTION_WORKFLOW,
                        ref="v2.12.6", allow=move.get("allow", True), fields=move.get("fields", fields),
                        run_command=lost)["request_id"]
            outcomes.append(result)
        except (ValueError, Timeout) as exc:
            outcomes.append(type(exc).__name__ + ": " + str(exc))
    first = work / "output/first/process.json"
    return dict(calls=calls, retained=retained, outcomes=outcomes,
                phases=[t["status"] for t in json.loads(first.read_bytes())["timings"]])


def observe(request):
    ticks = [0]
    api = SimpleNamespace(prefix="fixture", raw=lambda _: policy.canonical(request["reply"]))
    return process_runs.observe(api, request["operation"], CANDIDATE, seconds=3, poll=1,
        clock=lambda: ticks[0], wait=lambda n: ticks.__setitem__(0, ticks[0] + n))["id"]


def coordinator(request):
    with TemporaryDirectory() as tmp, patch.object(process_state, "ROOT", Path(tmp)):
        work = Path(tmp)
        match request["kind"]:
            case "publication":
                return publication(work, request)
            case "observe":
                return observe(request)
            case "receipt":
                return receipt(work, request)
            case "preflight":
                suites, reasons = process_preflight.selection(request["paths"])
                identity = {"suites": suites, "reasons": reasons}
                local = {"identity": identity, "status": "local-preflight-only", "evidence": {},
                         "fast_tests": process_preflight.FAST_TESTS}
                if "receipt" in request:
                    process_preflight.validate_pass({**local, **request["receipt"]}, identity)
                return local
        raise ValueError("Unknown operation")
