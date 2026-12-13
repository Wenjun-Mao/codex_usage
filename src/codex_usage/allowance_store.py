"""Durable quota observations with deduplicated, content-free provenance."""
import hashlib
import json
import zlib
from dataclasses import asdict

from codex_usage.allowance_models import QuotaObservation
from codex_usage.allowance_credits import CreditBalance
from codex_usage.history_quota_journal import certify_current_change, earliest_append, generation


def observation_key(observation: QuotaObservation) -> str:
    return hashlib.sha256(json.dumps(asdict(observation), sort_keys=True).encode()).hexdigest()


def store_observations(connection, observations, *, source_key: str, provenance: str):
    grouped = {}
    for observation in observations:
        values = asdict(observation)
        if provenance == "recovered":
            values.pop("timestamp")
        key = hashlib.sha256(json.dumps(values, sort_keys=True).encode()).hexdigest()
        if provenance == "recovered":
            key = "recovered:" + key
        grouped.setdefault(key, []).append(observation)
    for key, group in grouped.items():
        observation = group[0]
        times = {item.timestamp for item in group}
        existing = connection.execute("""select timestamps_blob, timestamp, last_timestamp, sample_count
            from quota_observations where observation_key = ?""", (key,)).fetchone()
        previous = []
        if existing and existing[0]:
            previous = json.loads(zlib.decompress(existing[0]))
            times.update(previous)
        ordered = sorted(times)
        blob = zlib.compress(json.dumps(ordered).encode()) if provenance == "recovered" else None
        recover_merge = bool(previous and provenance == "recovered")
        before = generation(connection) if existing or blob is not None else None
        written = connection.execute(
            """insert into quota_observations values (?,?,?,?,?,?,?,?,?,?,?,?)
            on conflict(observation_key) do update set timestamp=excluded.timestamp,
            last_timestamp=excluded.last_timestamp, sample_count=excluded.sample_count,
             timestamps_blob=excluded.timestamps_blob
            where quota_observations.timestamp is not excluded.timestamp
               or quota_observations.last_timestamp is not excluded.last_timestamp
               or quota_observations.sample_count is not excluded.sample_count
               or quota_observations.timestamps_blob is not excluded.timestamps_blob""",
            (key, ordered[0], ordered[-1], len(ordered),
             observation.limit_id, observation.slot, observation.plan,
             observation.used_percent, observation.duration_minutes,
             observation.resets_at, observation.reset_credits, blob),
        )
        fresh_blob = not existing and written.rowcount == 1 and blob is not None
        if fresh_blob:
            # Both the observation and its first provenance refer to exactly
            # these samples. Lexical endpoints alone cannot bound UTC time.
            first = earliest_append(times)
            certify_current_change(connection, first, before)
        elif (written.rowcount and recover_merge
                and tuple(existing[1:]) == (previous[0], previous[-1], len(previous))
                and previous == sorted(set(previous)) and ordered[0] == previous[0]):
            # The UPSERT changes only membership, preserving the stored row's
            # first timestamp, tie order, metadata and every existing sample.
            certify_current_change(connection, earliest_append(times.difference(previous)), before)
        provenance_write = connection.execute("insert or ignore into quota_provenance values (?,?,?)",
                                              (key, source_key, provenance))
        if fresh_blob and provenance_write.rowcount and before is not None:
            certify_current_change(connection, first, before + 1)
        elif (existing and provenance_write.rowcount
                and connection.execute("""select 1 from quota_provenance
                    where observation_key=? and provenance=? and source_key<>? limit 1""",
                    (key, provenance, source_key)).fetchone() is not None):
            # Raw evidence projects distinct provenance labels. Adding a
            # second source with the same label changes none of the points.
            prior_to_origin = None if before is None else before + written.rowcount
            certify_current_change(connection, 1e300, prior_to_origin)


def store_read(connection, read, run_id):
    cursor = connection.execute(
        "insert into quota_reads(capture_run_id,timestamp,plan,lifetime_tokens,diagnostics) values (?,?,?,?,?)",
        (run_id, read.timestamp, read.plan, read.lifetime_tokens, read.diagnostics),
    )
    store_observations(connection, read.observations, source_key=f"read:{cursor.lastrowid}", provenance="live")
    credits = read.credits or CreditBalance(diagnostic="credits_unavailable")
    connection.execute("insert into credit_observations values (?,?,?,?,?)",
                       (cursor.lastrowid, credits.balance, credits.has_credits,
                        credits.unlimited, credits.diagnostic))


def cache_observations(connection, file_key, observations):
    connection.executemany("insert or ignore into quota_cache values (?,?,?)", [
        (file_key, observation_key(item), json.dumps(asdict(item), sort_keys=True)) for item in observations
    ])


def synchronize_quota_cache(connection):
    for row in connection.execute("select * from quota_cache"):
        store_observations(connection, (QuotaObservation(**json.loads(row["observation_json"])),),
                           source_key=row["file_key"], provenance="parsed")
    connection.execute("delete from quota_cache")
