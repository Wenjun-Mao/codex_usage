"""Read local release timings, oldest candidate first. Never publication proof."""
import argparse
import json
from pathlib import Path

from release.process_timeline import build_timeline


def _clock(seconds):
    if seconds is None:
        return "unknown"
    if seconds < 60:
        return f"{seconds:.1f}s"
    minutes, remainder = divmod(round(seconds), 60)
    return f"{minutes}:{remainder:02d}"


def markdown(report):
    journey = report["journey"]
    public = report["candidates"][-1]["public"]
    lines = [f"# Release {report['version']} timing", "",
        "Offline observations only, not publication proof. Times in m:ss or seconds.", "",
        "| Candidate | Candidate outcome | Workflow | Intent to observation | Hosted wall | Runner work |",
        "| --- | --- | --- | ---: | ---: | ---: |"]
    for index, candidate in enumerate(report["candidates"], 1):
        for name, workflow in candidate["workflows"].items():
            if (name != "qualification" and workflow["observation"] == "unobserved"
                    and not workflow["intent_at"] and not workflow["run"] and workflow["wall_seconds"] is None):
                continue
            lines.append(f"| {index}. `{candidate['source']}` | {candidate['outcome']} | {name} "
                f"| {_clock(workflow['intent_to_observed_seconds'])} | {_clock(workflow['wall_seconds'])} "
                f"| {_clock(workflow['runner_seconds'])} |")
    lines += ["", "Observations include interrupted waits. Runner work includes parallel jobs, not elapsed time.",
        f"First intent to observed qualification: {_clock(journey['first_intent_to_qualification_observed_seconds'])}.", ""]
    for index, candidate in enumerate(report["candidates"], 1):
        detail = candidate["qualification_detail"]
        failed = [name for name, row in detail["jobs"].items() if row["failed"]]
        if failed:
            lines.append(f"Candidate {index} failed jobs: {', '.join(failed)}.")
        for field, label in (("last_finished", "last parallel job"), ("longest_visual", "longest visual interval")):
            for gate in detail["fanout"][field]:
                job = detail["jobs"][gate]
                line = (f"Candidate {index} {label}: {gate}, eligibility wait {_clock(job['wait_seconds'])}, "
                    f"execution {_clock(job['execution_seconds'])}")
                if field == "last_finished":
                    line += f", finished {_clock(job['finish_offset_seconds'])} after workflow creation"
                lines.append(line + ".")
    final = report["candidates"][-1]
    lines += ["", "| Candidate | Target | Mode | Step | Runtime preparation |", "| --- | --- | --- | ---: | ---: |"]
    for index, candidate in enumerate(report["candidates"], 1):
        for target, runtime in candidate["qualification_detail"]["runtimes"].items():
            lines.append(f"| {index} | {target} | {runtime['mode'] or 'unknown'} | {_clock(runtime['step_seconds'])} "
                f"| {_clock(runtime['preparation_seconds'])} |")
    if final["inspection_seconds"]:
        lines += ["", "Final candidate inspections: " + ", ".join(map(_clock, final["inspection_seconds"])) + "."]
    if not public["completed_at"]:
        return "\n".join([*lines, "", "No completed public verification observed.", ""])
    lines += ["",
        "| Through both public checks | Elapsed |", "| --- | ---: |",
        f"| First coordinator preflight (excludes earlier setup) | {_clock(journey['first_preflight_to_public_checks_seconds'])} |",
        f"| First dispatch intent | {_clock(journey['first_intent_to_public_checks_seconds'])} |",
        f"| Final candidate dispatch intent | {_clock(journey['final_intent_to_public_checks_seconds'])} |"]
    if journey["approved_at"]:
        lines.append(f"| Explicit approval | {_clock(journey['approval_to_public_checks_seconds'])} |")
    lines += ["", f"Public checks: {_clock(public['wall_seconds'])}. "
        f"Catalog ready to completion: {_clock(public['catalog_to_completion_seconds'])}.",
        f"Observed catalog wait: {_clock(public['catalog_wait_seconds'])}. "
        f"Downloads and checks: {_clock(public['download_and_check_seconds'])}."]
    return "\n".join(lines) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directories", type=Path, nargs="+", help="Process directories under output/")
    parser.add_argument("--approved-at", help="Explicit ISO-8601 approval timestamp with UTC offset")
    parser.add_argument("--json", action="store_true", help="Emit JSON instead of Markdown")
    args = parser.parse_args(argv)
    try:
        report = build_timeline(args.directories, approved_at=args.approved_at)
    except ValueError as error:
        parser.error(str(error))
    if args.json:
        print(json.dumps(report, indent=2, allow_nan=False))
    else:
        print(markdown(report), end="")


if __name__ == "__main__":
    main()
