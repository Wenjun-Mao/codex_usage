"""Synthetic all-target input histories, with no real browser or network access."""
from copy import deepcopy

from importlib import import_module as load_tool

measure = load_tool("verification.hover_measurements")
cases = load_tool("verification.visual_cases")
PROCESS = {"schema": 1, "status": "completed", "seconds": 100.,
    "limit_seconds": 600, "ownership": "owned-process-tree"}


def measurements(*, policy=measure.STRICT, context=None):
    log = measure.HoverMeasurements(policy=policy)
    for case in cases.expected_cases("hover"):
        for target in range(3):
            record = log.recorder(case, target)
            for phase in measure.PHASES:
                record({"phase": phase, "seconds": .01,
                    "baseline": deepcopy(measure.HIDDEN) if phase != "hide" else None,
                    "matched": deepcopy(measure.MATCHED[phase])})
    result = {"observation_contract": measure.observation_schema(policy), "observations": log.rows,
        "timing_context": context or {"execution": "local", "source": None, "origin": None, "binding": None}}
    result["observation_summary"] = measure.validate_measurements(result, policy=policy)
    return result


def hosted_measurements(source):
    from journal_fixture import JournalFixture
    fixture = JournalFixture(repository_id=source["repository_id"])
    policy = load_tool("release.latency_context").hosted_policy(source)
    context = {"execution": "hosted", "source": deepcopy(source),
        "origin": {"run": 77, "attempt": 1, "job": "visual"}, "binding": None}
    return measurements(policy=policy, context=context), fixture.journal
