"""Reuse window calculations under transactional source invalidation."""
import hashlib
import json
import math

from codex_usage.allowance_window_tracking import ensure_tracking, tracking_valid
from codex_usage.history_quota_journal import earliest_change

WINDOW_CACHE_REVISION = 4


def _digest(key, start, end, result):
    data = json.dumps((key, float(start), float(end), result), allow_nan=False, separators=(",", ":"))
    return hashlib.sha256(data.encode()).hexdigest()


def _verified_fit(key, row):
    payload, start, end = row
    try:
        fit = json.loads(payload)
        if (type(start) in (float, int) and type(end) in (float, int) and start <= end
                and isinstance(fit, dict) and fit.pop("_digest", None) == _digest(key, start, end, fit)):
            return fit
    except (TypeError, ValueError, OverflowError, RecursionError):
        pass
    return None


class WindowCalculationCache:
    """Read from a pinned snapshot; stage fits for revision-checked publication.

    Segmentation and ordered cost prefixes remain authoritative. Never infer
    immutability from a window's age, closure, timestamp or source generation.
    """

    def __init__(self, connection, pricing_revision, report_revision, coverage_complete):
        self.connection = connection
        self.contract = (WINDOW_CACHE_REVISION, pricing_revision, report_revision, coverage_complete)
        self.loaded = {}
        self.pending = {}
        self.trusted = tracking_valid(connection)
        self.dirty = {row[0]: (row[1], row[2]) for row in connection.execute(
            "select kind, start, end from allowance_window_dirty")} if self.trusted else {}
        if any(kind not in ("usage", "quota")
               or not all(type(value) in (float, int) and math.isfinite(value) for value in span)
               or span[0] > span[1] for kind, span in self.dirty.items()):
            self.trusted = False
            self.dirty = {}

    def verify_quota(self, previous, current):
        if previous == current:
            return
        # A later append can hide a lost dirty row. The independent journal
        # certifies a lower bound, not an end: replay the entire affected tail.
        first = earliest_change(self.connection, previous, current)
        if first is None:
            self.trusted = False
        else:
            self.dirty["quota"] = (first, 1e300)

    def result(self, window, scope, build):
        state = tuple(getattr(window, field) for field in window.__dataclass_fields__ if field != "points")
        # Fresh segmentation supplies all boundary/identity decisions. Source
        # tracking covers interior changes without hashing every observation.
        inputs = (scope, state, len(window.points), window.points[0].to_dict(), window.points[-1].to_dict())
        key = hashlib.sha256(json.dumps((self.contract, inputs),
            separators=(",", ":"), allow_nan=False).encode()).hexdigest()
        if key not in self.loaded:
            row = self.connection.execute("select report_json, start, end from allowance_window_cache where cache_key=?", (key,)).fetchone() if self.trusted else None
            cached = _verified_fit(key, row) if row else None
            if cached is not None and not self._affected(row[1], row[2]):
                self.loaded[key] = cached
            else:
                result, start, end = build()
                signed = {**result, "_digest": _digest(key, start, end, result)}
                self.pending[key] = (json.dumps(signed), start, end)
                self.loaded[key] = result
        return self.loaded[key]

    def _affected(self, start, end):
        usage, quota = self.dirty.get("usage"), self.dirty.get("quota")
        # A changed earlier prefix can alter floating-point cancellation even
        # when the event lies before this window's first observation.
        return ((usage is not None and usage[0] <= end)
                or (quota is not None and quota[0] <= end and quota[1] >= start))

    def finish(self, connection):
        # Keep only this build's full-history and capture-causal windows, not
        # every evolving version of an active window or old pricing contract.
        ensure_tracking(connection)
        generation = connection.execute("select coalesce(max(last_used), 0)+1 from allowance_window_cache").fetchone()[0]
        connection.executemany("insert or replace into allowance_window_cache values (?,?,?,?,?)",
            [(key, *value, generation) for key, value in self.pending.items()])
        connection.executemany("update allowance_window_cache set last_used=? where cache_key=?",
            [(generation, key) for key in self.loaded])
        connection.execute("delete from allowance_window_cache where last_used != ?", (generation,))
        connection.execute("delete from allowance_window_dirty")
