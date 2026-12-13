"""Canonical fit references preserve independent history ownership and cache bytes."""
from copy import deepcopy
from dataclasses import replace
from datetime import datetime, timedelta, timezone
import json

import pytest

from codex_usage.allowance_cost_pace import CostPrefix
from codex_usage.allowance_display_history import display_history
from codex_usage.allowance_preparation import AllowancePreparation
from codex_usage.allowance_queries import _build_from_costs
from codex_usage.allowance_report_codec import decode_report, encode_report
from codex_usage.allowance_reset_economics import reset_history
from test_allowance_reset_boundaries import AT, point


def test_builder_indices_and_generic_capture_identity_produce_the_same_report(monkeypatch):
    live = [point(0, 50), point(1, 60), point(2, 70), point(6, 0, 174), point(7, 10, 174)]
    tied = live[1]
    offset = datetime.fromisoformat(tied.timestamp).astimezone(timezone(timedelta(hours=-5)))
    task = [point(-1, 30), replace(tied, timestamp=offset.isoformat()),
            replace(tied, timestamp=offset.isoformat(), used_percent=80), point(5, 95)]
    points = [*live, *task, live[-1]]
    provenance = {p: {"Live probe" if p in live else "Task snapshot"} for p in points}
    times = [(AT + timedelta(hours=hour)).timestamp() for hour in range(-1, 8)]
    prefix = CostPrefix(times, [float(i) for i in range(len(times) + 1)], [0] * (len(times) + 1))
    anchors = [live[-1]]
    monkeypatch.setattr("codex_usage.allowance_queries.credit_history", lambda _: [])
    monkeypatch.setattr("codex_usage.allowance_queries.load_quota_evidence",
                        lambda _: (points, provenance, set(live)))
    refs = {}
    report = _build_from_costs(None, (), status={"active_buckets": [p.to_dict() for p in anchors]},
                               preparation=AllowancePreparation(None, reuse_history=False),
                               cost_prefix=prefix, window_capture_indices=refs)
    captures = report["display_history"]["captures"]
    assert report["display_history"]["uncertain"]
    assert report["reset_history"]["uncertain"]
    assert refs and any(refs.values())
    assert len(captures) == len(set(points))
    assert report["reset_history"]["captures"] is captures
    for window in report["windows"]:
        assert all(type(p) is dict and captures[i] is p
                   for p, i in zip(window["points"], refs[id(window)], strict=True))

    generic = deepcopy(report)
    for window in generic["windows"]:
        window["points"] = [dict(p) for p in window["points"]]
    generic["display_history"] = display_history(points, provenance, generic["windows"], anchors, live_points=live)
    generic["reset_history"] = reset_history(generic["display_history"], set(live), anchors, generic["windows"],
                                             prefix, coverage_complete=True)
    assert generic == report
    payload = encode_report(report, window_capture_indices=refs)
    assert payload == encode_report(generic)
    restored = decode_report(payload)
    assert restored == report
    assert encode_report(restored) == payload


def partition():
    captures = [{"timestamp": str(i)} for i in range(3)]
    windows = [dict(points=captures[:2]), dict(points=captures[2:])]
    history = dict(captures=captures, periods=[dict(capture_indices=[2, 0], fit_indices=[1])],
                   uncertain=[dict(capture_indices=[1], fit_indices=[])], cross_boundary_fit_indices=[0])
    return dict(windows=windows, headline=None, qualified=[], history=[], display_history=history)


@pytest.mark.parametrize("bad", [[], [True, 1], [-1, 1], [3, 1], [1, 0], [0, 0], (0, 1)])
def test_encoder_rejects_sidecar_that_cannot_prove_the_actual_point_references(bad):
    report = partition()
    first, second = report["windows"]
    refs = {id(first): bad, id(second): [2]}
    with pytest.raises(ValueError, match="Invalid canonical allowance window capture references"):
        encode_report(report, window_capture_indices=refs)


@pytest.mark.parametrize("damage", [
    dict(capture_indices=[2, 1]), dict(capture_indices=[2]), dict(capture_indices=[2, 3]),
    dict(capture_indices=[2, False]), dict(capture_indices=[2, "0"]),
    dict(fit_indices=[0, 1]), dict(fit_indices=[]), dict(fit_indices=[True]), dict(fit_indices=[2]),
])
def test_encode_and_decode_reject_inexact_ownership(damage):
    report = partition()
    payload = json.loads(encode_report(report))
    assert decode_report(json.dumps(payload)) == report
    report["display_history"]["periods"][0].update(damage)
    payload["report"]["display_history"]["periods"][0].update(damage)
    with pytest.raises(ValueError, match="Allowance display|allowance display"):
        encode_report(report)
    with pytest.raises(ValueError, match="Allowance display|allowance display"):
        decode_report(json.dumps(payload))
