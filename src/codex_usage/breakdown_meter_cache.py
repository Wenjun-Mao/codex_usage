"""Private, lossless storage for dense raw meter day partitions."""

import hashlib
import json

METER_PACK_MIN_ROWS = 512
_METER_HEADER = "meter-1:"


class InvalidMeterCache(ValueError):
    """The cached raw meter day needs to be rebuilt from the pinned ledger."""


def is_packed(payload):
    return isinstance(payload, str) and payload.startswith(_METER_HEADER)


class MeterReadings:
    """Defer export of quota observations until their day or context is encoded."""

    def __init__(self, points, provenance, directory):
        self.points = points
        self._provenance = provenance
        self._directory = directory
        self._labels = {sources: ", ".join(sorted(sources)) for sources in set(provenance.values())}
        self._canonical = ({point: point for point in provenance}
                           if directory is None and len(points) != len(provenance) else None)

    def _representative(self, point):
        if self._directory is not None:
            return self._directory.ordered[self._directory.positions[point]]
        if self._canonical is not None:
            return self._canonical[point]
        return point

    def exported(self, points):
        if self._directory is not None:
            return [self._directory.exported(point) for point in points]
        return [dict(self._representative(p).to_dict(), provenance=self._labels[self._provenance[p]])
                for p in points]

    def day_payload(self, points):
        if len(points) < METER_PACK_MIN_ROWS:
            return self.exported(points)
        groups, rows = {}, []
        for item in points:
            p = self._representative(item)
            label = self._labels[self._provenance[p]]
            group = (p.limit_id, p.slot, p.plan, label)
            index = groups.setdefault(group, len(groups))
            rows.append((p.timestamp, p.used_percent, p.duration_minutes, p.resets_at, p.reset_credits, index))
        packed = json.dumps((list(groups), rows), separators=(",", ":"))
        digest = hashlib.sha256(packed.encode("ascii")).hexdigest()
        return f"{_METER_HEADER}{digest}:{packed}"


def read_meter_payload(payload):
    """Return ordinary ordered reading dictionaries for either supported layout."""
    if payload is None:
        return []
    try:
        if not is_packed(payload):
            plain = json.loads(payload) if isinstance(payload, str) else payload
            if type(plain) is list and all(type(point) is dict for point in plain):
                return plain
            raise ValueError("Invalid JSON meter day")
        end = len(_METER_HEADER) + 64
        digest, packed = payload[len(_METER_HEADER):end], payload[end + 1:]
        if payload[end:end + 1] != ":" or digest != hashlib.sha256(packed.encode("ascii")).hexdigest():
            raise ValueError("Meter day checksum mismatch")
        groups, rows = json.loads(packed)
        if type(groups) is not list or type(rows) is not list or not groups or not rows or len(groups) > len(rows):
            raise ValueError("Invalid meter cache groups or rows")
        templates = []
        for group in groups:
            if type(group) is not list or len(group) != 4 or any(type(field) is not str for field in group):
                raise ValueError("Invalid meter cache group")
            limit_id, slot, plan, provenance = group
            templates.append({"timestamp": "", "limit_id": limit_id, "slot": slot, "plan": plan,
                              "used_percent": None, "duration_minutes": None, "resets_at": None,
                              "reset_credits": None, "provenance": provenance})
        points = []
        for row in rows:
            if type(row) is not list or len(row) != 6:
                raise ValueError("Invalid meter cache row")
            stamp, used, duration, reset, credits, index = row
            if type(index) is not int or not 0 <= index < len(templates):
                raise ValueError("Invalid meter cache row")
            point = templates[index].copy()
            point["timestamp"] = stamp
            point["used_percent"] = used
            point["duration_minutes"] = duration
            point["resets_at"] = reset
            point["reset_credits"] = credits
            points.append(point)
        return points
    except (TypeError, ValueError, RecursionError) as error:
        raise InvalidMeterCache("Malformed raw meter day cache") from error
