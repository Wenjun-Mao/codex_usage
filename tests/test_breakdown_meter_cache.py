"""Dense meter storage and command parity against ordinary day dictionaries."""

from dataclasses import replace
from datetime import UTC, datetime, timedelta
import hashlib
import json
from pathlib import Path
from random import Random
from runpy import run_path
from zoneinfo import ZoneInfo

import pytest

from codex_usage import breakdown_reports as reports
from codex_usage.agent_reports import render_ledger_report
from codex_usage.allowance_captures import CaptureDirectory
from codex_usage.allowance_models import QuotaObservation
from codex_usage.allowance_store import store_observations
from codex_usage.breakdown_commands import BreakdownScopeExpired
from codex_usage.breakdown_display import display_partitions
from codex_usage.breakdown_meter_cache import InvalidMeterCache, MeterReadings, read_meter_payload
from codex_usage.breakdown_readings import display_day, partition_meter_readings, partition_readings
from codex_usage.ledger_schema import increment_ledger_revision, open_ledger

breakdown_home = run_path(str(Path(__file__).resolve().parents[1] / "scripts/usage_breakdown_fixture.py"))["breakdown_home"]
NOW = datetime(2026, 11, 2, 18, tzinfo=UTC)
RESET = int((NOW + timedelta(days=3)).timestamp())
OBSERVED_DAY = "2026-11-01"


@pytest.mark.parametrize("eager", [False, True])
def test_dense_local_day_keeps_raw_order_conflicts_and_both_dst_hours(eager):
    timezone = ZoneInfo("America/Toronto")
    first = datetime(2026, 11, 1, 4, 50, tzinfo=UTC)
    points = [QuotaObservation((first + timedelta(seconds=i * 10)).astimezone(
        timezone if i % 3 else UTC).isoformat(), "codex" if i % 7 else "review",
        "secondary", "pro" if i < 500 else "team", i / 100, 10080 if i % 11 else None,
        RESET - (i // 400) * 3600, i // 10) for i in range(800)]
    earlier = replace(points[1], timestamp="2026-10-31T23:59:00-04:00", used_percent=99)
    later = replace(points[-1], timestamp="2026-11-02T00:00:00-05:00", used_percent=0)
    points.extend([earlier, later, replace(points[30], used_percent=90)])
    Random(2).shuffle(points)
    # Equal values can have different JSON and repr. Keep the first one with merged labels.
    signed_zero = replace(points[0], used_percent=-0.0)
    changed_type = replace(points[1], used_percent=7, resets_at=42)
    points[:0] = [signed_zero, changed_type]
    points.extend([replace(signed_zero, used_percent=0), replace(changed_type, used_percent=7.0, resets_at=42.0)])
    provenance = {p: frozenset({"Task snapshot"} if i % 2 else {"Live probe", "Recovered task snapshot"})
                  for i, p in enumerate(points)}
    directory = CaptureDirectory(points, provenance) if eager else None
    canonical = {p: dict(p.to_dict(), provenance=", ".join(sorted(labels))) for p, labels in provenance.items()}
    expected = [canonical[p] for p in points]
    days, extent, partitioned = partition_meter_readings(MeterReadings(points, provenance, directory), timezone)
    plain_days, plain_extent, plain = partition_readings(expected, "weekly", timezone)
    assert list(days.items()) == list(plain_days.items())
    assert extent == plain_extent
    assert partitioned.keys() == plain.keys()
    for key, payload in partitioned.items():
        assert json.dumps(read_meter_payload(payload)) == json.dumps(plain[key])
    dense = "meter:" + OBSERVED_DAY
    assert isinstance(partitioned[dense], str)
    assert len(partitioned[dense].encode()) < len(json.dumps(plain[dense]).encode()) * .4
    assert isinstance(partitioned["meter:2026-10-31"], list)
    assert {"-04:00", "-05:00"} <= {p["timestamp"][-6:] for p in plain[dense]}
    for name, reduced in display_partitions(expected, "weekly", timezone).items():
        selected = display_day(name, timezone, lambda key: read_meter_payload(partitioned.get(key)))
        assert json.dumps(selected) == json.dumps(reduced)


@pytest.mark.parametrize("payload", ["{", "[]null", '{"unknown":1}', "meter-1:" + "0" * 64 + ":[]"])
def test_malformed_meter_payload_is_rejected(payload):
    with pytest.raises(InvalidMeterCache):
        read_meter_payload(payload)


def test_packed_rows_cannot_use_python_negative_or_boolean_indices():
    for index in (-1, False, 1):
        packed = json.dumps([[["codex", "secondary", "pro", "Live probe"]],
                            [[NOW.isoformat(), 9.0, None, None, None, index]]])
        checksum = hashlib.sha256(packed.encode("ascii")).hexdigest()
        with pytest.raises(InvalidMeterCache):
            read_meter_payload(f"meter-1:{checksum}:{packed}")


def _dense_home(home):
    path = breakdown_home(home, now=NOW, projects=2, days=4, extended=True)
    start = datetime(2026, 11, 1, 4, tzinfo=UTC)
    readings = tuple(QuotaObservation((start + timedelta(seconds=i * 14)).isoformat(),
        "codex", "secondary", "pro", 24.0, 10080, RESET, 3) for i in range(540))
    conflict = replace(readings[120], used_percent=18.0, plan="team")
    with open_ledger(path) as writer:
        store_observations(writer, readings, source_key="synthetic-task", provenance="parsed")
        store_observations(writer, (readings[120], conflict), source_key="synthetic-backfill", provenance="recovered")
        increment_ledger_revision(writer)
        writer.commit()
    return path


def _render(home, selected="all", *, action=None, history="deferred", keys=()):
    return render_ledger_report(home, range_name=selected, project_keys=keys, theme="night",
        timezone_name="America/Toronto", now=NOW, allowance_history=history,
        breakdown_action=json.dumps(action) if action else None)


def _at(report, **state):
    return next(a for a in report.breakdown_navigation["actions"]
                if all(a["state"][key] == value for key, value in state.items()))


def _meter_row(path):
    with open_ledger(path, read_only=True) as reader:
        rows = reader.execute("select cache_key, html from rendered_reports where cache_key like ?",
                              ("breakdown-account:%:meter:" + OBSERVED_DAY,)).fetchall()
    assert len(rows) == 1
    return rows[0]


def _journey(home, keys):
    today = _render(home, "today")
    full = _render(home)
    exact = _render(home, action=_at(full, detail="readings:" + OBSERVED_DAY))
    balance = _render(home, action=_at(full, overlay="balance"))
    previous = _render(home, "yesterday", history="eager")
    filtered = _render(home, keys=keys)
    filtered_exact = _render(home, keys=keys, action=_at(filtered, detail="readings:" + OBSERVED_DAY))
    warm = _render(home)
    return today, full, exact, balance, previous, filtered, filtered_exact, warm


def test_issued_cold_and_warm_queries_match_plain_storage(tmp_path, monkeypatch):
    path = _dense_home(tmp_path)
    with open_ledger(path, read_only=True) as reader:
        keys = [reader.execute("select project_key from ledger_projects order by project_key").fetchone()[0]]
    prepare_evidence = reports.prepare_evidence

    def plain_evidence(*args, **kwargs):
        return prepare_evidence(*args, **{**kwargs, "packed_meter": False})

    with monkeypatch.context() as patcher:
        patcher.setattr(reports, "prepare_evidence", plain_evidence)
        expected = _journey(tmp_path, keys)
    _, plain = _meter_row(path)
    with open_ledger(path) as writer:
        writer.execute("delete from rendered_reports where cache_key like 'breakdown%'")
        writer.execute("delete from history_preparation_cache where slot like 'display-day-2:%'")
        writer.commit()
    actual = _journey(tmp_path, keys)
    key, packed = _meter_row(path)
    assert len(packed.encode()) < len(plain.encode()) * .4
    assert json.dumps(read_meter_payload(packed)) == plain
    with open_ledger(path, read_only=True) as reader:
        assert json.dumps(reports.load(reader, key)) == plain
    for legacy, dense in zip(expected, actual, strict=True):
        assert dense.html == legacy.html
        assert dense.breakdown_navigation == legacy.breakdown_navigation
        assert dense.ledger_revision == legacy.ledger_revision
    assert "Exact captured allowance readings" in actual[2].html
    assert "Conflicting account readings are disclosed" in actual[2].html
    assert "Recovered task snapshot, Task snapshot" in actual[2].html
    assert actual[1].html == actual[-1].html


@pytest.mark.parametrize("damage", ["raw", "missing-context"])
def test_issued_reading_recovers_bad_pack_and_lazy_chart_recovers_missing_context(tmp_path, damage):
    path = _dense_home(tmp_path)
    today = _render(tmp_path, "today")
    key, packed = _meter_row(path)
    with open_ledger(path) as writer:
        if damage == "raw":
            writer.execute("update rendered_reports set html=? where cache_key=?", (packed[:-1], key))
        else:
            removed = writer.execute("delete from rendered_reports where cache_key=?",
                (key.replace(":meter:", ":meter-context:"),)).rowcount
            assert removed == 1
        writer.commit()
    if damage == "raw":
        # The fall-back day becomes visible for the first time in All.
        full = _render(tmp_path)
        action = _at(full, detail="readings:" + OBSERVED_DAY)
        # Force the separate raw-read path while leaving the good chart reusable.
        with open_ledger(path) as writer:
            writer.execute("update rendered_reports set html=? where cache_key=?", ("[]", key))
            writer.commit()
        exact = _render(tmp_path, action=action)
        assert "Exact captured allowance readings" in exact.html
        assert _render(tmp_path, action=action).html == exact.html
    else:
        assert _render(tmp_path).ledger_revision == today.ledger_revision
    assert _meter_row(path)[1] == packed
    with open_ledger(path, read_only=True) as reader:
        assert reader.execute("select 1 from rendered_reports where cache_key=?",
            (key.replace(":meter:", ":meter-context:"),)).fetchone()


def test_layout_upgrade_keeps_the_prior_namespace_readable(tmp_path, monkeypatch):
    path = _dense_home(tmp_path)
    prepare_evidence = reports.prepare_evidence

    def legacy_evidence(*args, **kwargs):
        return prepare_evidence(*args, **{**kwargs, "packed_meter": False})

    with monkeypatch.context() as patcher:
        patcher.setattr(reports, "BREAKDOWN_REVISION", 8)
        patcher.setattr(reports, "prepare_evidence", legacy_evidence)
        legacy = _render(tmp_path)
    key, payload = _meter_row(path)
    old = _at(legacy, detail="readings:" + OBSERVED_DAY)
    with pytest.raises(BreakdownScopeExpired):
        _render(tmp_path, action=old)
    current = _render(tmp_path)
    assert current.ledger_revision == legacy.ledger_revision
    assert current.breakdown_navigation["scope"] != legacy.breakdown_navigation["scope"]
    with open_ledger(path, read_only=True) as reader:
        rows = reader.execute("select cache_key, html from rendered_reports where cache_key like ?",
            ("breakdown-account:%:meter:" + OBSERVED_DAY,)).fetchall()
        assert len(rows) == 2
        assert dict(rows)[key] == payload
        assert json.dumps(read_meter_payload(next(row[1] for row in rows if row[0] != key))) == payload
    exact = _render(tmp_path, action=_at(current, detail="readings:" + OBSERVED_DAY))
    assert "Exact captured allowance readings" in exact.html


def test_cold_packed_write_rejects_revision_advance(tmp_path, monkeypatch):
    path = _dense_home(tmp_path)
    prepare_account = reports.prepare_account

    def advancing(*args, **kwargs):
        data = prepare_account(*args, **kwargs)
        with open_ledger(path) as writer:
            increment_ledger_revision(writer)
            writer.commit()
        return data

    with monkeypatch.context() as patcher:
        patcher.setattr(reports, "prepare_account", advancing)
        pinned = _render(tmp_path, "today")
    with open_ledger(path, read_only=True) as reader:
        assert not reader.execute("select 1 from rendered_reports where cache_key like 'breakdown-account:%'").fetchone()
    current = _render(tmp_path, "today")
    assert current.ledger_revision == pinned.ledger_revision + 1
    assert _meter_row(path)[1].startswith("meter-1:")
