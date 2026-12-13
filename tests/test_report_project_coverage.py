"""Unresolved activity must not silently look like a complete zero-token selection."""
from datetime import UTC, datetime
import json
from zoneinfo import ZoneInfo

import pytest

from codex_usage import agent_capture, agent_reports
from codex_usage.agent_paths import ledger_database_path
from codex_usage.agent_reports import render_ledger_report
from codex_usage.ledger_schema import open_ledger
from codex_usage.project_transitions import ProjectTransition
from codex_usage.report_project_coverage import _summarize, project_coverage_notice
from codex_usage.session_history import PAGE_KEY_PREFIX
from codex_usage.session_history_invalidation import mark_history_invalidations
from test_paginated_history import PAGE, THREAD, corpus

KEY = PAGE_KEY_PREFIX + PAGE
LOCAL = ZoneInfo("America/Toronto")


def _capture(home):
    result = agent_capture.capture_once(home, request_kind="manual", max_workers=1,
                                        auto_transitions=False)
    assert result.outcome == "success", result.error
    return result


def _report(home, keys=None, *, period="today"):
    return render_ledger_report(home, range_name=period, project_keys=keys, theme="night",
                                timezone_name=str(LOCAL), now=datetime(2026, 12, 12, 16, tzinfo=UTC))


def _notice(report):
    return report.html.split('<h2>Project Breakdown</h2>', 1)[1].split('class="chart-scroll', 1)[0]


@pytest.fixture
def stuck(tmp_path, monkeypatch):
    monkeypatch.setattr(agent_capture, "capture_quota_read", lambda *_: None)
    legacy, page, _ = corpus(tmp_path / "sessions", 120)
    _capture(tmp_path)
    before = _report(tmp_path)
    assert "No Codex usage was found" in before.html and _report(tmp_path).cache_hit
    original = page.read_bytes()
    legacy.unlink()
    other = page.with_suffix(".replacement")
    other.write_bytes(original.replace(b'"total_tokens": 150', b'"total_tokens": 180'))
    other.replace(page)
    assert _capture(tmp_path).status.coverage.stale_sources == 1
    return tmp_path, page, original, before


def test_warning_even_without_a_project_row_and_clears_on_repair(stuck):
    home, page, original, before = stuck
    blocked = _report(home)
    assert blocked.ledger_revision > before.ledger_revision and not blocked.cache_hit
    assert "No verified usage in this selection" in blocked.html
    assert "No Codex usage was found" not in blocked.html
    assert "No usage found" not in blocked.html
    assert "No hourly usage found" not in blocked.html
    assert "100.0% complete" not in blocked.html
    assert "Only verified usage is included." in blocked.html
    assert "1 source could not be fully verified." in blocked.html
    assert "0 source files and 0 bytes" not in blocked.html
    assert "repo (2026-10-12)" in _notice(blocked)
    assert "dates of any missing usage are unknown" in _notice(blocked)
    assert THREAD not in _notice(blocked) and str(home) not in _notice(blocked)
    assert _report(home).cache_hit
    other = page.with_suffix(".restored")
    other.write_bytes(original)
    other.replace(page)
    assert not _capture(home).status.coverage.stale_sources
    after = _report(home)
    assert after.ledger_revision > blocked.ledger_revision and not after.cache_hit
    assert "No Codex usage was found" in after.html
    assert "No usage found for this range." in after.html
    assert "could not be fully verified" not in after.html
    assert "repo (2026-10-12)" not in _notice(after)


def test_missing_data_is_not_reported_as_zero_in_charts_or_tables(stuck):
    report = _report(stuck[0], period="7d")
    assert "No verified usage" in report.html
    for label in ("No usage found", "No hourly usage found", "No daily usage found"):
        assert label not in report.html


def test_escaping_alias_filters_and_html_revision(stuck, monkeypatch):
    home = stuck[0]
    with open_ledger(ledger_database_path(home)) as db:
        db.execute("update ledger_projects set label=?", ("Test<&>",))
        db.execute("update ledger_contexts set project_aliases_json=?", (json.dumps(["chosen"]),))
        db.commit()
    with monkeypatch.context() as patch:
        patch.setattr(agent_reports, "REPORT_RENDER_REVISION", 51)
        _report(home, ["chosen"])
    selected = _report(home, ["chosen"])
    assert not selected.cache_hit
    assert "Test&lt;&amp;&gt;" in _notice(selected)
    assert "Test<" not in _notice(selected)
    assert "Test" not in _notice(_report(home, ["unrelated"]))


def test_transition_applies_to_the_verified_event_not_an_unknown_missing_date(stuck):
    with open_ledger(ledger_database_path(stuck[0])) as db:
        source = db.execute("select project_key from ledger_projects limit 1").fetchone()[0]
        def notice(when, thread, selected):
            transition = ProjectTransition(source, "repo", "new-project", "new display",
                                           when, 100, thread_ids=(thread,))
            return project_coverage_notice(db, [selected], [transition], LOCAL)
        earlier = datetime(2026, 10, 12, tzinfo=UTC)
        assert "new display" in notice(earlier, THREAD, "new-project")
        assert "new display" in notice(earlier, THREAD, source)
        assert not notice(earlier, "unrelated", "new-project")
        assert not notice(datetime(2026, 10, 15, tzinfo=UTC), THREAD, "new-project")
        db.execute("update ledger_projects set label='/sensitive/path'")
        assert "/sensitive" not in project_coverage_notice(db, [], [], LOCAL)
        db.execute("update ledger_projects set label=?", (THREAD,))
        assert THREAD not in project_coverage_notice(db, [], [], LOCAL)


def test_unattributed_history_never_invents_a_project(tmp_path, monkeypatch):
    monkeypatch.setattr(agent_capture, "capture_quota_read", lambda *_: None)
    legacy, _, _ = corpus(tmp_path / "sessions")
    legacy.write_bytes(legacy.read_bytes()[:-1])
    _capture(tmp_path)
    result = _notice(_report(tmp_path))
    assert "no verified project label" in result
    assert THREAD not in result and "repo (" not in result


@pytest.mark.parametrize("outcome", ["failed", "interrupted"])
def test_same_revision_failure_and_recovery_cannot_reuse_success_as_empty(tmp_path, monkeypatch, outcome):
    monkeypatch.setattr(agent_capture, "capture_quota_read", lambda *_: None)
    corpus(tmp_path / "sessions")
    _capture(tmp_path)
    good = _report(tmp_path)
    assert _report(tmp_path).cache_hit and good.status.coverage.complete
    ledger = ledger_database_path(tmp_path)
    run = agent_capture._begin_capture(ledger, "manual")
    with open_ledger(ledger) as db:
        db.execute("update capture_runs set outcome=?, completed_at=started_at, error=? where run_id=?",
                   (outcome, "sensitive-retry-path", run))
        db.commit()
    warning = _report(tmp_path)
    assert warning.ledger_revision == good.ledger_revision and warning.status.coverage.complete
    assert "Latest capture did not finish" in warning.html
    assert "No verified usage" in warning.html and "sensitive-retry-path" not in warning.html
    assert "No Codex usage was found" not in warning.html
    assert "No usage found" not in warning.html
    assert _report(tmp_path).cache_hit
    recovered = agent_capture._begin_capture(ledger, "manual")
    with open_ledger(ledger) as db:
        db.execute("update capture_runs set outcome='success', completed_at=started_at where run_id=?",
                   (recovered,))
        db.commit()
    repaired = _report(tmp_path)
    assert repaired.ledger_revision == good.ledger_revision
    assert "Latest capture did not finish" not in repaired.html
    assert "No Codex usage was found" in repaired.html


def test_invalidated_opening_is_not_a_verified_suffix_at_the_same_revision(tmp_path, monkeypatch):
    monkeypatch.setattr(agent_capture, "capture_quota_read", lambda *_: None)
    legacy, _, _ = corpus(tmp_path / "sessions")
    legacy.unlink()
    _capture(tmp_path)
    initial = _report(tmp_path)
    assert "Missing opening history: repo" in _notice(initial)
    assert _report(tmp_path).cache_hit
    with open_ledger(ledger_database_path(tmp_path)) as db:
        db.execute("begin immediate")
        mark_history_invalidations(db, [KEY])
        db.commit()
    after = _report(tmp_path)
    assert after.ledger_revision == initial.ledger_revision
    assert "Missing opening history: repo" not in _notice(after)
    assert "repo (2026-10-12)" in _notice(after)


def test_stale_retained_page_remains_visible_when_it_disappears(stuck):
    home, page, _, _ = stuck
    page.unlink()
    _capture(home)
    message = _notice(_report(home))
    assert "repo (2026-10-12)" in message and "retained" in message


def test_most_recent_affected_label_cannot_be_buried_by_alphabetical_order():
    latest = {name: datetime(2026, 10, 12, tzinfo=UTC).date() for name in "abcdef"}
    latest["z"] = datetime(2026, 12, 12, tzinfo=UTC).date()
    summary = _summarize(latest)
    assert summary.startswith("z (2026-12-12)") and summary.endswith(" and 1 more")
    assert _summarize(latest, dated=False) == "z, a, b, c, d, e and 1 more"


@pytest.mark.parametrize("incomplete", [True, False])
def test_deleted_file_with_uncaptured_suffix_remains_explicit(tmp_path, monkeypatch, incomplete):
    from codex_usage.ledger_queries import load_ledger_records
    from test_paginated_history import meta, rollout_name, tokens, write_rows

    monkeypatch.setattr(agent_capture, "capture_quota_read", lambda *_: None)
    page = write_rows(tmp_path / "sessions" / rollout_name(), [meta(), tokens(100)])
    size = page.stat().st_size
    if incomplete:
        with page.open("a") as stream:
            stream.write(json.dumps(tokens(150)) + "\n")
        monkeypatch.setattr(agent_capture, "CAPTURE_FILE_QUANTUM_BYTES", size)
    before = _capture(tmp_path)
    assert before.status.coverage.complete == (not incomplete)
    assert sum(r.usage.total_tokens for r in load_ledger_records(ledger_database_path(tmp_path))) == 100
    page.unlink()
    after = _capture(tmp_path)
    assert after.status.coverage.complete == (not incomplete)
    assert after.status.coverage.pending_files == 0
    assert sum(r.usage.total_tokens for r in load_ledger_records(ledger_database_path(tmp_path))) == 100
    report = _report(tmp_path)
    assert ("retained histories" in _notice(report)) == incomplete
    assert ("No verified usage" in report.html) == incomplete
    if incomplete:
        assert report.status.coverage.source_state
        assert before.status.coverage.source_state != report.status.coverage.source_state


def test_out_of_range_bad_disclosure_metadata_does_not_break_the_report(stuck):
    home = stuck[0]
    with open_ledger(ledger_database_path(home)) as db:
        db.execute("update ledger_contexts set project_aliases_json='null'")
        db.commit()
    assert "no verified project label" in _notice(_report(home))


def test_non_uuid_task_label_is_not_a_project_name(stuck):
    with open_ledger(ledger_database_path(stuck[0])) as db:
        db.execute("update ledger_projects set label='private-thread-7'")
        db.execute("""insert into ledger_tasks
                    select 'private-thread-7',parent_task_id,usage_role,title,project_id,cwd,
                           first_seen_at,last_seen_at from ledger_tasks limit 1""")
        db.execute("update ledger_usage_events set task_id='private-thread-7'")
        message = project_coverage_notice(db, [], [], LOCAL)
        assert "private-thread-7" not in message
        assert "no verified project label" in message
