"""Offline timing observations do not grant publication authority."""
from datetime import UTC, datetime, timedelta
import json

import pytest

from release_tooling_support import load_tool


timeline = load_tool("release.process_timeline")
cli = load_tool("release_timeline")


def at(second):
    return (datetime(2026, 12, 13, tzinfo=UTC) + timedelta(seconds=second)).isoformat().replace("+00:00", "Z")


def phase(name, start, end, status="completed"):
    return {"phase": name, "started_at": at(start), "completed_at": at(end), "status": status}


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data))


@pytest.fixture
def process(tmp_path, monkeypatch):
    monkeypatch.setattr(timeline, "ROOT", tmp_path)

    def make(name="private-path", *, intent=10, phases=None, run=100):
        directory = tmp_path / "output" / name
        if phases is None:
            phases = [phase("local-preflight", 0, 9), phase("qualification-observation", 11, 30),
                phase("public-verification", 70, 100), phase("receipt-generation", 101, 102)]
        data = {"schema": 1, "candidate": {"sha": f"{run:040x}", "version": "1.2.3"},
            "operations": {"qualification": {"created_at": at(intent), "run": run}},
            "timings": phases}
        write(directory / "process.json", data)
        return directory, data

    return make


def sidecar():
    return {"schema": 1, "version": "1.2.3", "catalogStartedAt": at(75), "catalogReadyAt": at(92),
        "downloadsCompletedAt": at(99), "catalogRequests": 2}


def verification(data, ready):
    return {"schema": 1, "version": "1.2.3", "commit": data["candidate"]["sha"], "verifiedAt": at(ready),
        "targets": [{"target": target, "qualifiedArtifactEqual": True, "catalogHashEqual": True}
            for target in timeline.TARGETS]}


def test_journey_includes_earlier_interruption_and_partial_candidate(process):
    prior, _ = process("early", run=1, intent=1, phases=[
        phase("qualification-observation", 2, 5, "interrupted-or-failed")])
    pending, _ = process("middle", run=2, intent=6, phases=[])
    final, data = process()
    write(final / "public/verification.json", verification(data, 92))
    result = timeline.build_timeline([prior, pending, final], approved_at="2026-12-12T18:59:59-05:00")
    assert [c["outcome"] for c in result["candidates"]] == [
        "interrupted-or-failed", "partial", "public-checks-completed"]
    journey = result["journey"]
    assert journey["first_intent_to_public_checks_seconds"] == 99
    assert journey["final_intent_to_public_checks_seconds"] == 90
    assert journey["first_intent_to_qualification_observed_seconds"] == 29
    assert journey["approval_to_public_checks_seconds"] == 101
    assert journey["first_preflight_to_public_checks_seconds"] is None
    assert result["candidates"][0]["workflows"]["qualification"]["runner_seconds"] is None
    interrupted = timeline.build_timeline([prior])
    assert interrupted["candidates"][0]["workflows"]["qualification"]["intent_to_observed_seconds"] == 4
    assert interrupted["journey"]["first_intent_to_qualification_observed_seconds"] is None
    public = result["candidates"][-1]["public"]
    assert public["catalog_to_completion_seconds"] == 8
    assert public["catalog_wait_seconds"] is public["download_and_check_seconds"] is None


def test_mirror_and_repeat_observers_do_not_multiply_wall_or_work(process):
    directory, data = process()
    data["operations"]["dry-run"] = {"run": 200, "created_at": at(32)}
    data["timings"].extend([phase("dry-run-observation", 33, 35, "interrupted-or-failed"),
        phase("dry-run-observation", 37, 43), phase("dry-run-observation", 56, 57)])
    write(directory / "process.json", data)
    write(directory / "timings.json", {"candidate": data["candidate"], "phases": data["timings"],
        "workflows": {"dry-run": {"run": 200, "attempt": 1, "wall_seconds": 8,
            "concurrent_runner_seconds": 13, "jobs": [{"execution_seconds": 7}, {"execution_seconds": 6}]}}})
    result = timeline.build_timeline([directory])
    dry = result["candidates"][0]["workflows"]["dry-run"]
    assert dry["wall_seconds"] == 8 and dry["runner_seconds"] == 13
    assert dry["intent_to_observed_seconds"] == 11
    assert cli.markdown(result).count("| dry-run ") == 1
    assert result["journey"]["approval_to_public_checks_seconds"] is None


def test_catalog_polling_and_download_are_inside_coordinator_interval(process):
    directory, data = process()
    write(directory / "public/verification.json", verification(data, 99))
    write(directory / "public/verification-timing.json", sidecar())
    result = timeline.build_timeline([directory])
    public = result["candidates"][0]["public"]
    assert public["wall_seconds"] == 30
    assert public["catalog_requests"] == 2
    assert public["catalog_wait_seconds"] == 17
    assert public["download_and_check_seconds"] == 7
    assert public["catalog_to_completion_seconds"] == 8
    assert result["journey"]["public_checks_completed_at"] == at(100)


@pytest.mark.parametrize("change", [{"version": "9.9.9"}, {"catalogRequests": True},
    {"catalogRequests": 0}, {"catalogReadyAt": at(74)}, {"downloadsCompletedAt": at(101)},
    {"catalogStartedAt": "2026-12-13T00:01:15"}, {"schema": 2}])
def test_invalid_sidecar_does_not_manufacture_split(process, change):
    directory, data = process()
    write(directory / "public/verification.json", verification(data, 99))
    write(directory / "public/verification-timing.json", {**sidecar(), **change})
    public = timeline.build_timeline([directory])["candidates"][0]["public"]
    assert public["catalog_wait_seconds"] is public["download_and_check_seconds"] is None
    assert public["wall_seconds"] == 30


@pytest.mark.parametrize("fault", ["stale", "directory", "truncated"])
def test_missing_or_conflicting_timing_never_replaces_a_completed_download(process, fault):
    directory, data = process(phases=[{**phase("public-verification", 70, 100), "verified_after_downloads": True}])
    write(directory / "public/verification.json", verification(data, 98))
    path = directory / "public/verification-timing.json"
    if fault == "stale":
        write(path, sidecar())
    elif fault == "directory":
        path.mkdir()
    else:
        path.write_text("{")
    public = timeline.build_timeline([directory])["candidates"][0]["public"]
    assert public["wall_seconds"] == 30
    assert public["catalog_ready_at"] is public["download_and_check_seconds"] is None


def test_recheck_does_not_move_first_completion_or_mix_in_later_transfer(process):
    directory, data = process(phases=[phase("public-verification", 40, 65),
        phase("public-verification", 70, 100)])
    write(directory / "public/verification.json", verification(data, 92))
    write(directory / "public/verification-timing.json", sidecar())
    write(directory / "receipt.json", {"verified_at": at(60), "path": "private-name"})
    public = timeline.build_timeline([directory])["candidates"][0]["public"]
    assert public["completed_at"] == at(65) and public["catalog_to_completion_seconds"] == 5
    assert public["download_and_check_seconds"] is None


def test_first_public_timing_is_not_lost_when_recheck_overwrites_files(process):
    directory, data = process(phases=[
        {**phase("public-verification", 70, 100), "verification": sidecar(), "verified_after_downloads": True},
        phase("public-verification", 130, 160)])
    newer = {**sidecar(), "catalogStartedAt": at(140), "catalogReadyAt": at(150),
        "downloadsCompletedAt": at(159)}
    write(directory / "public/verification.json", verification(data, 159))
    write(directory / "receipt.json", {"verified_at": at(99)})
    write(directory / "public/verification-timing.json", newer)
    public = timeline.build_timeline([directory])["candidates"][0]["public"]
    assert public["catalog_ready_at"] == at(92) and public["downloads_completed_at"] == at(99)
    assert public["catalog_requests"] == 2
    del data["timings"][0]["verification"]
    write(directory / "process.json", data)
    public = timeline.build_timeline([directory])["candidates"][0]["public"]
    assert public["catalog_ready_at"] is None and public["downloads_completed_at"] is None


def test_last_parallel_job_uses_common_clock_not_longest_run_or_wait(process):
    directory, data = process()
    jobs = {gate: {"job": name, "execution_seconds": 10, "eligibility_wait_seconds": 1,
        "finish_offset_seconds": 11, "conclusion": "success"} for gate, name in timeline.JOBS.items()}
    jobs["core"].update(execution_seconds=25, finish_offset_seconds=26)
    jobs["visual-overlay"].update(eligibility_wait_seconds=20, finish_offset_seconds=30)
    jobs["visual-speed"].update(execution_seconds=12, finish_offset_seconds=32)
    jobs["native"].update(finish_offset_seconds=60)
    data["workflows"] = {"qualification": {"run": 100, "jobs": list(jobs.values())}}

    def report():
        write(directory / "process.json", data)
        result = timeline.build_timeline([directory])
        return result["candidates"][0]["qualification_detail"]["fanout"], cli.markdown(result)

    fanout, summary = report()
    assert fanout == {"last_finished": ["visual-speed"], "longest_visual": ["visual-overlay"]}
    assert "finished 32.0s after workflow creation" in summary
    assert "visual-overlay, eligibility wait 20.0s, execution 10.0s" in summary
    jobs["visual-overlay"]["finish_offset_seconds"] = 32
    assert set(report()[0]["last_finished"]) == {"visual-overlay", "visual-speed"}
    for job in jobs.values():
        del job["finish_offset_seconds"], job["conclusion"]
    assert report()[0] == {"last_finished": [], "longest_visual": ["visual-overlay"]}
    del jobs["visual-speed"]["execution_seconds"]
    assert report()[0] == {"last_finished": [], "longest_visual": []}


def test_qualification_summary_distinguishes_runtime_cost_from_parallel_job_wall(process):
    directory, data = process()
    data["timings"].append(phase("independent-inspection", 32, 34))
    data["workflows"] = {"qualification": {"run": 100, "attempt": 1, "wall_seconds": 20, "jobs": [
        {"job": timeline.JOBS["core"], "execution_seconds": 12, "eligibility_wait_seconds": 1,
            "steps": [{"name": timeline.RUNTIME_STEPS["core"], "seconds": 9}]},
        {"job": timeline.JOBS["visual-overlay"], "execution_seconds": 7, "conclusion": "failure"}]}}
    write(directory / "process.json", data)
    result = timeline.build_timeline([directory])
    detail = result["candidates"][0]["qualification_detail"]
    assert detail["runtimes"]["linux-core"] == {"step_seconds": 9, "preparation_seconds": None, "mode": None}
    assert detail["jobs"]["core"]["wait_seconds"] == 1
    assert detail["jobs"]["visual-overlay"]["failed"] and "failed jobs: visual-overlay" in cli.markdown(result)
    assert result["candidates"][0]["inspection_seconds"] == [2]
    manifest = {"source": data["candidate"]}
    runtime = {"schema": 1, "run": 100, "attempt": 1,
        "manifest_sha256": timeline.fingerprint(manifest), "runtime_preparation": {
        "linux-core": {"target": "linux-core", "mode": "built", "reason": "producer-or-download/ValueError",
            "seconds": 8.83},
        "macos-package": {"target": "macos-package", "mode": "restored", "seconds": 2.42}}}
    record = {"source": data["candidate"], "manifest": manifest, "manifest_sha256": timeline.fingerprint(manifest),
        "qualification_run": 100, "qualification_attempt": 1}
    write(directory / "inspection/qualified.json", record)
    write(directory / "inspection/runtime-timing.json", runtime)
    result = timeline.build_timeline([directory])
    runtimes = result["candidates"][0]["qualification_detail"]["runtimes"]
    assert runtimes["linux-core"] == {"step_seconds": 9, "preparation_seconds": 8.83, "mode": "fallback"}
    assert runtimes["macos-package"] == {"step_seconds": None, "preparation_seconds": 2.42, "mode": "restored"}
    write(directory / "inspection/qualified.json", {**record, "qualification_attempt": 2})
    with pytest.raises(ValueError, match="Candidate 1"):
        timeline.build_timeline([directory])


@pytest.mark.parametrize("row", [None, {"status": "interrupted-or-failed"}, {"status": "running"},
    {"completed_at": None}, {"started_at": "not a date"}, {"completed_at": at(69)}])
def test_no_completion_inferred_from_status_receipt_or_sidecar(process, row):
    directory, data = process(phases=[] if row is None else [{**phase("public-verification", 70, 100), **row}])
    data["status"] = "publicly-verified"
    write(directory / "process.json", data)
    write(directory / "public/verification.json", verification(data, 92))
    write(directory / "public/verification-timing.json", sidecar())
    write(directory / "receipt.json", {"verified_at": at(92)})
    result = timeline.build_timeline([directory])
    assert result["journey"]["first_intent_to_public_checks_seconds"] is None
    assert result["candidates"][0]["outcome"] != "public-checks-completed"


def test_incomplete_targets_or_missing_intent_cannot_imply_full_journey(process):
    directory, data = process()
    del data["operations"]["qualification"]["created_at"]
    write(directory / "process.json", data)
    assert timeline.build_timeline([directory])["journey"]["final_intent_to_public_checks_seconds"] is None
    public = verification(data, 92)
    public["targets"].pop()
    write(directory / "public/verification.json", public)
    assert timeline.build_timeline([directory])["journey"]["public_checks_completed_at"] is None


def test_nonpublishing_pilot_distinguishes_inspection_and_dry_run_from_delivery(process):
    directory, data = process(phases=[phase("qualification-observation", 11, 32),
        phase("qualification-inspection", 33, 43)])
    data["operations"]["qualification"]["attempt"] = 1

    def check(status, outcome):
        write(directory / "process.json", {**data, "status": status})
        report = timeline.build_timeline([directory])
        assert report["candidates"][0]["outcome"] == outcome
        assert report["journey"]["final_intent_to_public_checks_seconds"] is None
        assert "No completed public verification" in cli.markdown(report)

    check("qualified-not-published", "qualified-not-published")
    check("dry-run-complete-not-published", "partial")
    data["operations"]["dry-run"] = {"run": 101, "attempt": 1}
    data["timings"].append(phase("dry-run-observation", 45, 57))
    data["selected"] = {"run": 100, "attempt": 1}
    check("dry-run-complete-not-published", "dry-run-complete-not-published")
    data["selected"]["attempt"] = 2
    check("dry-run-complete-not-published", "partial")


def test_cli_read_only_sanitized_both_formats_and_errors(process, capsys, tmp_path):
    directory, _ = process()
    write(directory / "receipt.json", {"path": "private-doc", "verified_at": at(91)})
    before = {p: (p.read_bytes(), p.stat().st_mtime_ns) for p in directory.rglob("*") if p.is_file()}
    cli.main([str(directory), "--json"])
    machine = capsys.readouterr().out
    result = json.loads(machine)
    assert result["purpose"] == "timing-only"
    assert result["candidates"][0]["public"]["catalog_to_completion_seconds"] == 9
    cli.main([str(directory)])
    human = capsys.readouterr().out
    assert "not publication proof" in human and "1:30" in human
    assert "private" not in machine + human
    assert before == {p: (p.read_bytes(), p.stat().st_mtime_ns) for p in directory.rglob("*") if p.is_file()}
    with pytest.raises(SystemExit, match="2"):
        cli.main([str(tmp_path / "private-outside")])
    assert "private" not in capsys.readouterr().err


def test_reject_escape_duplicate_wrong_order_and_ambiguous_approval(process, tmp_path):
    directory, _ = process()
    later, _ = process("later", run=42, intent=15)
    for paths in ([directory, directory], [later, directory], [tmp_path]):
        with pytest.raises(ValueError):
            timeline.build_timeline(paths)
    with pytest.raises(ValueError):
        timeline.build_timeline([directory], approved_at="2026-12-13T00:00:00")
    outside = tmp_path / "outside"
    write(outside / "verification-timing.json", sidecar())
    (directory / "public").symlink_to(outside, target_is_directory=True)
    with pytest.raises(ValueError):
        timeline.build_timeline([directory])
