"""Resume causal pace state only after a complete unchanged-prefix certificate."""
from dataclasses import asdict

from codex_usage.allowance_models import QuotaObservation
from codex_usage.allowance_pace_evidence import Continuity, Cursor
from codex_usage.allowance_pace_groups import group_time
from codex_usage.history_preparation_cache import encode


def _pack(values, restored=None):
    unique, refs = (list(restored[0]), list(restored[1])) if restored is not None else ([], [])
    positions = {tuple(value): index for index, value in enumerate(unique)}
    for value in values[len(refs):]:
        if value not in positions:
            positions[value] = len(unique)
            unique.append(value)
        refs.append(positions[value])
    return unique, refs


def _unpack(packed, count, width):
    values, refs = packed
    if len(refs) != count or any(not isinstance(value, list) or len(value) != width for value in values):
        raise ValueError("Invalid pace checkpoint shape")
    if any(type(index) is not int or not 0 <= index < len(values) for index in refs):
        raise ValueError("Invalid pace checkpoint reference")
    values = list(map(tuple, values))
    return [values[index] for index in refs], {value: value for value in values}


class PaceCheckpoint:
    def __init__(self, cache, point):
        self.cache = cache
        self.slot = "pace-2:" + encode([point.limit_id, point.duration_minutes])
        saved = cache.read(self.slot)
        self.saved = None
        self.restored = None
        if (isinstance(saved, dict) and type(saved.get("count")) is int and saved["count"] > 0
                and type(saved.get("end")) in (int, float)
                and cache.prefix_unchanged(saved.get("dependency"), saved["end"])):
            self.saved = saved

    def saved_prefix(self):
        return self.saved if self.saved and "layout" in self.saved else None

    def layout_changed(self, layout):
        return layout is not (self.saved or {}).get("layout")

    def restore(self, groups, first_known):
        saved = self.saved
        if saved is None:
            return None
        count = saved["count"]
        if (count > len(groups) or saved["end"] != group_time(groups[count - 1])
                or saved.get("first_known") != first_known):
            return None
        try:
            raw = dict(saved["cursor"])
            continuity = dict(raw["continuity"])
            if continuity["previous"] is not None:
                continuity["previous"] = QuotaObservation(**continuity["previous"])
            raw["continuity"] = Continuity(**continuity)
            checkpoints, states = _unpack(saved["checkpoints"], count, 3)
            cycle_stats, stats = _unpack(saved["cycle_stats"], count, 4)
            cursor = Cursor(**raw)
            self.restored = saved
            return count, cursor, checkpoints, cycle_stats, states, stats
        except (KeyError, IndexError, TypeError, ValueError):
            return None

    def stage(self, groups, first_known, cursor, checkpoints, cycle_stats, layout):
        restored = self.restored or {}
        payload = {"dependency": self.cache.dependency, "count": len(groups),
            "end": group_time(groups[-1]), "first_known": first_known, "cursor": asdict(cursor),
            "checkpoints": _pack(checkpoints, restored.get("checkpoints")),
            "cycle_stats": _pack(cycle_stats, restored.get("cycle_stats"))}
        if layout is not None:
            payload["layout"] = layout
        self.cache.stage(self.slot, payload)
