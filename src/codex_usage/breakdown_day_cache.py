"""Reuse exact day reductions without decoding unchanged raw day payloads."""
import hashlib
import json
from datetime import datetime, timedelta

from codex_usage.breakdown_meter_cache import InvalidMeterCache, MeterReadings, is_packed, read_meter_payload
from codex_usage.breakdown_readings import display_day, partition_meter_readings
from codex_usage.history_preparation_cache import encode


class AccountDays:
    """Read and stage account day rows within the report's pinned snapshot."""

    def __init__(self, connection, writes, prefix, timezone, preparation, meter_partitions):
        self.connection = connection
        self.writes = writes
        self.prefix = prefix
        self.timezone = timezone
        self.preparation = preparation
        self.meter_partitions = meter_partitions
        self._recovered_meter = None

    def encoded(self, suffix):
        key = self.prefix + suffix
        if key in self.writes:
            value = self.writes[key]
            if not isinstance(value, str):
                value = self.writes[key] = json.dumps(value)
            return value
        row = self.connection.execute("select html from rendered_reports where cache_key=?", (key,)).fetchone()
        value = row[0] if row else None
        if suffix in self.meter_partitions and (value is None
                or (self.meter_partitions[suffix] and not is_packed(value))):
            raise InvalidMeterCache("Missing or invalid raw meter partition")
        return value

    def repair_meter(self, suffix):
        # Rebuild only the derived rows being consumed. Account evidence and the
        # write fence still belong to the original read transaction.
        if self._recovered_meter is None:
            points, provenance, _ = self.preparation.raw
            directory = self.preparation.__dict__.get("captures")
            _, _, self._recovered_meter = partition_meter_readings(
                MeterReadings(points, provenance, directory), self.timezone)
        _, day = suffix.split(":", 1)
        for name in ("meter:" + day, "meter-context:" + day):
            self.writes[self.prefix + name] = self._recovered_meter.get(name, [])


def reused_display_day(name, timezone, read_encoded, cache):
    prefix, day = name.split("-display:", 1)
    raw = ("meter:" if prefix == "meter" else "balance-points:") + day
    context = prefix + "-context:" + day
    inputs = {key: read_encoded(key) or "[]" for key in (raw, context)}
    signature = hashlib.sha256()
    for payload in inputs.values():
        value = payload.encode()
        signature.update(len(value).to_bytes(8, "big"))
        signature.update(value)
    fingerprint = signature.hexdigest()
    local = datetime.fromisoformat(day).replace(tzinfo=timezone)
    slot = "display-day-2:" + encode([str(timezone), name, local.timestamp(), (local + timedelta(days=1)).timestamp()])
    cached = cache.read(slot)
    if (isinstance(cached, dict) and cached.get("fingerprint") == fingerprint
            and isinstance(cached.get("result"), dict) and type(cached["result"].get("count")) is int
            and isinstance(cached["result"].get("points"), list)):
        return cached["result"]
    decode = read_meter_payload if prefix == "meter" else json.loads
    result = display_day(name, timezone, lambda key: decode(inputs[key]))
    cache.stage(slot, {"fingerprint": fingerprint, "result": result})
    return result
