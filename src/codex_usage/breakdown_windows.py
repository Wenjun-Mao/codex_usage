"""Observed weekly portions from the shared causal continuity checkpoints."""
import hashlib
import json
from datetime import datetime
from itertools import groupby

from codex_usage.allowance_pace_groups import group_conflict, group_point


def observed_windows(prepared):
    windows = {}
    for (limit, duration), series in prepared.series.items():
        if duration != 10080:
            continue
        def identity(index):
            start, boundary, _ = series.checkpoints[index]
            return start, boundary, group_conflict(series.groups[index])

        for (_, boundary, conflict), indices in groupby(range(len(series.groups)), identity):
            first = last = next(indices)
            for last in indices:
                pass
            # Conflicting captures are their own inspectable portion, not an
            # opening borrowed from the preceding compatible suffix.
            origin = first
            if conflict:
                boundary = "observation conflict"
            plan = "" if conflict else series.cycle_stats[last][3]
            opening = group_point(series.groups[origin]).timestamp
            ending = group_point(series.groups[last]).timestamp
            key = "window:" + hashlib.sha256(json.dumps(
                [limit, duration, series.times[origin], boundary, plan], separators=(",", ":")
            ).encode()).hexdigest()
            windows[key] = {"start": opening, "end": ending, "limit_id": limit,
                "duration_minutes": duration, "plan": plan, "boundary": boundary,
                "ambiguous": conflict, "full_at": series.cycle_stats[last][2],
                "corrections": series.cycle_stats[last][1],
                "closure": "ongoing" if last == len(series.groups)-1 else
                    series.checkpoints[last+1][1], "partial": True}
    return dict(sorted(windows.items(), key=lambda item: (datetime.fromisoformat(item[1]["end"]), item[0]), reverse=True))
