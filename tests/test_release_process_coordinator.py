"""Interruption exercises the real coordinator with synthetic external boundaries."""
import json

import pytest

from release_tooling_support import load_tool
from release_process_fixture import CANDIDATE, Transport

co = load_tool("release.process_coordinator")
state = load_tool("release.process_state")
policy = load_tool("release.policy")


@pytest.fixture
def flow(tmp_path, monkeypatch):
    monkeypatch.setattr(state, "ROOT", tmp_path)
    monkeypatch.setattr(co, "unchanged", lambda *a: None)
    monkeypatch.setattr(co, "preflight", lambda *a, **k: {"reused": False, "suites": list(policy.VISUALS)})
    monkeypatch.setattr(co, "ensure_tag", lambda *a, **k: "v2.12.6")
    monkeypatch.setattr(co, "write_receipt", lambda *a, **k: "synthetic-receipt.md")
    progress = state.Progress(tmp_path / "output/process", CANDIDATE)
    with progress.locked():
        api = Transport()
        yield co.Coordinator(progress, api=api, run_command=api.command), api, progress


def dispatches(api):
    return [call for call in api.calls if call[:3] == ["gh", "workflow", "run"]]


def inspections(api):
    return [call for call in api.calls if "scripts/qualification.py" in call]


def test_combined_prepare_reuses_only_current_inspection_and_stops_before_tag(flow, monkeypatch):
    coordinator, api, progress = flow
    with monkeypatch.context() as patch:
        patch.setattr(co, "ensure_tag", lambda *a, **k: pytest.fail("prepare must not create tags"))
        assert coordinator.prepare("v2.12.5", with_dry_run=True)["id"] == 100
    assert len(inspections(api)) == 1
    assert len(dispatches(api)) == 2 and "dry_run=true" in dispatches(api)[1]
    assert progress.data["status"] == "dry-run-complete-not-published"
    assert progress.data["selected"] == {"run": 100, "attempt": 1}
    assert coordinator.promote(100, 1) == "synthetic-receipt.md"
    assert len(inspections(api)) == 2 and len(dispatches(api)) == 3
    assert sum("scripts/verify_marketplace_release.cjs" in call for call in api.calls) == 1


def test_combined_prepare_rechecks_remote_head_before_dry_run(flow, monkeypatch):
    coordinator, api, progress = flow
    def guard(*args):
        if inspections(api):
            raise ValueError("changed remote")
    monkeypatch.setattr(co, "assert_remote_main", guard)
    with pytest.raises(ValueError, match="changed remote"):
        coordinator.prepare("v2.12.5", with_dry_run=True)
    assert len(dispatches(api)) == 1 and progress.data["status"] == "qualified-not-published"


def test_dry_run_resume_never_trusts_old_inspection_or_dispatches(flow):
    coordinator, api, progress = flow
    with pytest.raises(ValueError, match="Resume cannot dispatch"):
        coordinator.prepare(None, allow=False, with_dry_run=True)
    assert api.calls == []
    api.lose = policy.PROMOTION_WORKFLOW
    with pytest.raises(state.Pending):
        coordinator.prepare("v2.12.5", with_dry_run=True)
    api.bad_inspection = True
    with pytest.raises(ValueError, match="Independent inspection"):
        coordinator.resume(None)
    assert len(inspections(api)) == 2 and len(dispatches(api)) == 2
    assert "selected" not in progress.data


def test_combined_prepare_rejects_changed_hosted_receipt(flow):
    coordinator, api, progress = flow
    api.artifact_mismatch = True
    with pytest.raises(ValueError, match="inspections differ"):
        coordinator.prepare("v2.12.5", with_dry_run=True)
    assert len(dispatches(api)) == 2 and "selected" not in progress.data


@pytest.mark.parametrize("present", [False, True])
def test_combined_prepare_rejects_conflicting_dry_intent_before_preflight(flow, monkeypatch, present):
    coordinator, api, progress = flow
    monkeypatch.setattr(co, "preflight", lambda *a, **k: pytest.fail("unusable qualification"))
    if present:
        progress.data["operations"]["qualification"] = {"run": 91, "attempt": 1}
    progress.data["operations"]["dry-run"] = {"fields": {
        "qualification_run": "88", "qualification_attempt": "1", "dry_run": "true"}}
    with pytest.raises(state.Pending, match="Prior dry-run"):
        coordinator.prepare("v2.12.5", with_dry_run=True)
    assert not api.calls


@pytest.mark.parametrize("fault", ["verified-body", "hosted-dry-run", "promotion"])
def test_public_reinspection_must_match_full_dry_run_before_receipt(flow, fault):
    coordinator, api, progress = flow
    coordinator.prepare("v2.12.5", with_dry_run=True)

    def changed(args, **kwargs):
        api.command(args, **kwargs)
        if "dry_run=false" in args and fault == "hosted-dry-run":
            api.artifact_mismatch = True
        if "scripts/verify_marketplace_release.cjs" not in args:
            return
        directory = progress.directory / "public"
        if fault == "promotion":
            from release_process_fixture import write_public
            write_public(directory, publication=103)
        elif fault == "verified-body":
            path = directory / "qualified.json"
            path.write_bytes(policy.canonical({**json.loads(path.read_bytes()), "native": {"changed": True}}))

    coordinator.command = changed
    with pytest.raises(ValueError, match="Public qualification differs"):
        coordinator.promote(100, 1)
    assert progress.data["status"] == "uploaded-public-verification-pending"
    coordinator.command, api.artifact_mismatch = api.command, False
    assert coordinator.resume(None) == "synthetic-receipt.md"
    assert len(dispatches(api)) == 3


def test_prepare_and_explicit_promotion_preserve_all_boundaries(flow):
    coordinator, api, progress = flow
    result = coordinator.prepare("v2.12.5")
    assert result["id"] == 100 and len(dispatches(api)) == 1
    assert coordinator.promote(100, 1) == "synthetic-receipt.md"
    assert len(dispatches(api)) == 3 and progress.data["status"] == "publicly-verified"
    assert not any("package:vsix" in arg for args in api.calls for arg in args)
    assert set(progress.data["workflows"]) == {"qualification", "dry-run", "promotion"}
    assert progress.data["workflows"]["qualification"]["jobs"][0]["finish_offset_seconds"] == 20
    assert (progress.directory / "timings.json").exists()


def test_observation_resume_does_not_cross_new_publication_boundary(flow):
    coordinator, api, progress = flow
    with pytest.raises(state.Pending):
        coordinator.resume(None)
    assert api.calls == []
    coordinator.prepare("v2.12.5")
    coordinator.resume(None)
    assert len(dispatches(api)) == 1
    coordinator.dry_run(100, 1, allow=True)
    with pytest.raises(state.Pending, match="explicit promote"):
        coordinator.resume(None)
    assert len(dispatches(api)) == 2


def test_lost_qualification_reply_resumes_the_accepted_run_without_dispatch(flow):
    coordinator, api, progress = flow
    api.lose = policy.WORKFLOW
    with pytest.raises(state.Pending, match="unknown"):
        coordinator.prepare("v2.12.5")
    assert len(dispatches(api)) == 1
    assert coordinator.resume(None)["id"] == 100
    assert len(dispatches(api)) == 1


def test_pilot_recovers_lost_dispatch_and_allows_only_dry_run(flow, monkeypatch):
    coordinator, api, progress = flow
    monkeypatch.setattr(co, "ensure_tag", lambda *a, **k: pytest.fail("pilot must not create tags"))
    api.lose = policy.WORKFLOW
    with pytest.raises(state.Pending, match="unknown"):
        coordinator.prepare("v2.12.5", runtime_pilot=True)
    assert coordinator.resume(None)["id"] == 100
    assert len(dispatches(api)) == 1 and "runtime_pilot=true" in dispatches(api)[0]
    assert progress.data["operations"]["qualification"]["fields"] == {"runtime_pilot": "true"}
    coordinator.dry_run(100, 1, allow=True)
    assert progress.data["status"] == "dry-run-complete-not-published"
    with pytest.raises(ValueError, match="runtime pilot"):
        coordinator.promote(100, 1)
    assert len(dispatches(api)) == 2 and "dry_run=true" in dispatches(api)[1]


def test_pilot_must_match_its_dispatched_mode(flow):
    coordinator, api, _ = flow
    coordinator.prepare("v2.12.5", runtime_pilot=True)
    run = api.runs[100]
    run["display_title"] = run["display_title"].replace("Runtime pilot", "Qualify")
    with pytest.raises(ValueError, match="correlation"):
        coordinator.resume(None)
    assert len(dispatches(api)) == 1


def test_lost_promotion_reply_resumes_only_its_original_public_verification(flow):
    coordinator, api, progress = flow
    coordinator.prepare("v2.12.5")
    coordinator.dry_run(100, 1, allow=True)
    api.lose = policy.PROMOTION_WORKFLOW
    with pytest.raises(state.Pending, match="unknown"):
        coordinator.promote(100, 1)
    assert len(dispatches(api)) == 3
    assert coordinator.resume(None) == "synthetic-receipt.md"
    assert len(dispatches(api)) == 3


@pytest.mark.parametrize("fault", ["inspection", "dry-artifact", "source", "attempt", "qualification-failed"])
def test_failed_or_changed_proof_never_dispatches_a_publisher(flow, fault):
    coordinator, api, progress = flow
    coordinator.prepare("v2.12.5")
    if fault == "inspection":
        api.bad_inspection = True
    elif fault == "dry-artifact":
        api.artifact_mismatch = True
    else:
        key, value = {"source": ("head_sha", "c" * 40), "attempt": ("run_attempt", 2),
            "qualification-failed": ("conclusion", "failure")}[fault]
        api.runs[100][key] = value
        # The existing proof reader must observe this actual run afresh before promotion.
        def inspect(*args):
            co.finish(progress, api, "qualification", seconds=1)
        coordinator.inspect = inspect
    with pytest.raises((ValueError, KeyError)):
        coordinator.promote(100, 1)
    assert all("dry_run=false" not in call for call in dispatches(api))


def test_failed_partial_publisher_never_retries_or_generates_receipt(flow):
    coordinator, api, progress = flow
    coordinator.prepare("v2.12.5")
    coordinator.dry_run(100, 1, allow=True)
    api.lose = policy.PROMOTION_WORKFLOW
    with pytest.raises(state.Pending):
        coordinator.promote(100, 1)
    api.runs[102]["conclusion"] = "failure"
    with pytest.raises(ValueError, match="ended failure"):
        coordinator.resume(None)
    assert len(dispatches(api)) == 3 and not (progress.directory / "public").exists()
    assert progress.data["workflows"]["promotion"]["conclusion"] == "failure"
    coordinator.summary()
    assert "promotion (unsuccessful)" in (progress.directory / "timings.md").read_text()


@pytest.mark.parametrize("jobs_result", ["complete", "timeout", "cancelled-sibling", "missing-clock"])
def test_failed_qualification_observed_once_without_masking_original_error(flow, jobs_result):
    coordinator, api, progress = flow
    api.lose = policy.WORKFLOW
    with pytest.raises(state.Pending):
        coordinator.prepare("v2.12.5")
    api.runs[100]["conclusion"] = "failure"
    api.runs[100]["updated_at"] = "2026-10-17T20:00:28Z"
    if jobs_result == "missing-clock":
        del api.runs[100]["updated_at"]
    original = api.jobs

    def jobs(run, attempt):
        if jobs_result in ("timeout", "missing-clock"):
            raise TimeoutError("sensitive endpoint text")
        job = original(run, attempt)[0]
        rows = [{**job, "conclusion": "failure"}]
        if jobs_result == "cancelled-sibling":
            rows.append({**job, "name": "Cancelled", "started_at": None, "conclusion": "cancelled"})
        return rows

    api.jobs = jobs
    with pytest.raises(ValueError, match="Workflow 100 ended failure"):
        coordinator.resume(None)
    coordinator.summary()
    observed = progress.data["workflows"]["qualification"]
    assert observed["conclusion"] == "failure" and len(dispatches(api)) == 1
    assert not inspections(api) and "selected" not in progress.data
    assert observed["wall_seconds"] == (None if jobs_result == "missing-clock" else 28)
    if jobs_result in ("complete", "cancelled-sibling"):
        assert observed["jobs"][0]["conclusion"] == "failure"
        assert observed["concurrent_runner_seconds"] == (19 if jobs_result == "complete" else None)
    else:
        assert observed["unavailable"] == "TimeoutError" and "jobs" not in observed
        assert "sensitive" not in (progress.directory / "timings.json").read_text()
        assert ("unknown" in (progress.directory / "timings.md").read_text()) == (jobs_result == "missing-clock")


@pytest.mark.parametrize("when", ["2026-10-18T01:33:18Z", "2026-10-18T01:33:17Z"])
def test_optional_observation_must_match_verified_downloads(flow, when):
    coordinator, api, progress = flow
    coordinator.prepare("v2.12.5", with_dry_run=True)
    timing = {"schema": 1, "version": "2.12.6", "catalogRequests": 1,
        "catalogStartedAt": "2026-10-18T01:33:00Z", "catalogReadyAt": "2026-10-18T01:33:15Z",
        "downloadsCompletedAt": when}

    def verify(args, **kwargs):
        api.command(args, **kwargs)
        if "scripts/verify_marketplace_release.cjs" in args:
            (progress.directory / "public/verification-timing.json").write_bytes(policy.canonical(timing))

    coordinator.command = verify
    assert coordinator.promote(100, 1) == "synthetic-receipt.md"
    observation, = [row for row in progress.data["timings"] if row["phase"] == "public-verification"]
    assert observation["verified_after_downloads"] is True
    assert observation.get("verification") == (timing if when.endswith("18Z") else None)


def test_verifier_timeout_retains_truthful_uploaded_pending_status(flow):
    coordinator, api, progress = flow
    coordinator.prepare("v2.12.5")
    coordinator.dry_run(100, 1, allow=True)
    original = api.command
    def timeout(args, **kwargs):
        if "scripts/verify_marketplace_release.cjs" in args:
            raise TimeoutError()
        return original(args, **kwargs)
    coordinator.command = timeout
    with pytest.raises(TimeoutError):
        coordinator.promote(100, 1)
    assert progress.data["status"] == "uploaded-public-verification-pending"
    assert len(dispatches(api)) == 3


def test_failed_preflight_prevents_even_nonpublishing_dispatch(flow, monkeypatch):
    coordinator, api, progress = flow
    def failed(*args, **kwargs):
        raise AssertionError("stale date assertion")
    monkeypatch.setattr(co, "preflight", failed)
    with pytest.raises(AssertionError):
        coordinator.prepare("v2.12.5")
    assert api.calls == [] and progress.data["operations"] == {}
