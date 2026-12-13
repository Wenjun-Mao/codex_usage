"""Raw day partitions and the adjacent readings required for lazy display."""
from collections import defaultdict
from datetime import datetime
from operator import attrgetter, itemgetter

from codex_usage.breakdown_display import display_partitions, series


def _partition(points, timezone, timestamp, series_key):
    raw, context = defaultdict(list), defaultdict(list)
    ordered = []
    for point in points:
        at = datetime.fromisoformat(timestamp(point))
        stamp = at.timestamp()
        day = at.astimezone(timezone).date()
        raw[day].append(point)
        ordered.append((stamp, day, point))
    ordered.sort(key=itemgetter(0))
    days, previous = {}, {}
    for stamp, day, point in ordered:
        days[day] = stamp
        key = series_key(point)
        prior = previous.get(key)
        if prior is not None and prior[0] != day:
            old_day, old_point = prior
            context[day].append(old_point)
            context[old_day].append(point)
        previous[key] = (day, point)
    extent = [ordered[0][0], ordered[-1][0]] if ordered else []
    return {day.isoformat(): days[day] for day in raw}, extent, raw, context


def partition_readings(points, kind, timezone):
    """Preserve raw order and each series' two cross-day boundary neighbors."""
    prefix = "meter" if kind == "weekly" else "balance"
    raw_prefix = "meter:" if kind == "weekly" else "balance-points:"
    days, extent, raw, context = _partition(points, timezone, itemgetter("timestamp"),
                                            lambda point: series(point, kind))
    return days, extent, {
        **{raw_prefix + day.isoformat(): items for day, items in raw.items()},
        **{prefix + "-context:" + day.isoformat(): items for day, items in context.items()},
    }


def partition_meter_readings(readings, timezone):
    """Store dense days directly from raw quota objects."""
    days, extent, raw, context = _partition(readings.points, timezone, attrgetter("timestamp"),
                                            attrgetter("limit_id", "duration_minutes"))
    return days, extent, {
        **{"meter:" + day.isoformat(): readings.day_payload(items) for day, items in raw.items()},
        **{"meter-context:" + day.isoformat(): readings.exported(items) for day, items in context.items()},
    }


def display_day(name, timezone, read):
    """Reduce only a requested day, with exactly its original boundary context."""
    prefix, day = name.split("-display:", 1)
    raw_prefix = "meter:" if prefix == "meter" else "balance-points:"
    points = read(raw_prefix + day) or []
    if not points:
        return {"count": 0, "points": []}
    context = read(prefix + "-context:" + day) or []
    return display_partitions(points + context,
        "weekly" if prefix == "meter" else "balance", timezone)[name]
