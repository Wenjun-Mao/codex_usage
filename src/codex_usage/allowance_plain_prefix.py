"""Bounded quota row reuse within a pinned read-only ledger."""
from array import array
from dataclasses import dataclass
from datetime import UTC, date, datetime, timedelta
from hashlib import sha256
from itertools import chain
import json
from math import copysign
import re
import sqlite3
from sys import getsizeof
from threading import Lock

from codex_usage import allowance_usage_continuity as continuity
from codex_usage.dashboard_preparation_tracking import token
from codex_usage.history_quota_journal import prefix_unchanged
from codex_usage.ledger_schema import ReadOnlyLedgerConnection
from codex_usage.ledger_snapshot_identity import identify, snapshot_file


MAX_BYTES = 32 * 1024 * 1024
MIN_ROWS = 50_000
MAX_BLOCKS = 32
MAX_METADATA = 32_768
MAX_BLOBS = 16_384
SUFFIX_DAYS = 3
_UTC = re.compile(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T(?:[01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](?:\.[0-9]{6})?\+00:00")
_lock = Lock()
_memo = None


class _Miss(Exception):
    """A disposable optimization could not prove the authoritative rows."""


@dataclass(frozen=True, slots=True)
class _Block:
    stamps: bytes
    codes: bytes
    metadata: bytes
    checksum: bytes

    def size(self):
        return getsizeof(self) + sum(map(getsizeof, (self.stamps, self.codes, self.metadata, self.checksum)))


@dataclass(frozen=True, slots=True)
class _Prefix:
    identity: tuple
    dependency: tuple
    cutoff: str
    guard_until: int
    rows: int
    blocks: tuple
    blobs: bytes
    blob_checksum: bytes

    def size(self):
        scalar = (self.identity, self.dependency, self.cutoff, self.guard_until,
                  self.rows, self.blocks, self.blobs, self.blob_checksum)
        return (getsizeof(self) + sum(map(getsizeof, scalar))
                + sum(map(getsizeof, self.identity)) + sum(map(getsizeof, self.dependency))
                + sum(block.size() for block in self.blocks))


def _checksum(*fields):
    digest = sha256()
    for field in fields:
        digest.update(len(field).to_bytes(8, "little"))
        digest.update(field)
    return digest.digest()


def _snapshot(connection):
    source = snapshot_file(connection)
    if source is None:
        return None
    try:
        dependency = token(connection)
        schema = connection.execute("pragma schema_version").fetchone()[0]
        # First allowance publication adds its own receipt table and triggers.
        # Discount just that complete set, never arbitrary schema changes.
        installed, receipt = continuity.read(connection)
        if installed:
            if receipt is None:
                return None
            schema -= 1 + len(continuity.definitions())
        if dependency is None:
            return None
    except sqlite3.DatabaseError:
        return None
    return (*source, dependency[0], schema), dependency


def _publish(memo, identity, dependency):
    global _memo
    if identify(identity[0]) != identity[:3]:
        return
    with _lock:
        if (_memo is not None and _memo.identity == identity
                and _memo.dependency[1] > dependency[1]):
            return
        _memo = memo if memo is not None and memo.size() <= MAX_BYTES else None


def clear():
    global _memo
    with _lock:
        _memo = None


def _utc_stamp(stamp, known_days):
    if not isinstance(stamp, str) or _UTC.fullmatch(stamp) is None:
        return False
    day = stamp[:10]
    if day in known_days:
        return True
    try:
        if date.fromisoformat(day).isoformat() != day:
            return False
    except ValueError:
        return False
    known_days.add(day)
    return True


def _cutoff(connection):
    row = connection.execute("select timestamp from quota_observations order by timestamp desc limit 1").fetchone()
    if row is None or not _utc_stamp(row[0], set()):
        return None
    try:
        boundary = datetime.combine(date.fromisoformat(row[0][:10]) - timedelta(days=SUFFIX_DAYS),
                                    datetime.min.time(), tzinfo=UTC)
        # A day alone sorts before *all* spellings of a time on that day,
        # even with a space instead of T and a negative UTC offset.
        return boundary.date().isoformat(), int((boundary + timedelta(days=1)).timestamp())
    except (ValueError, OverflowError, OSError):
        return None


class _Pack:
    def __init__(self, identity, dependency, cutoff, previous=None):
        self.identity, self.dependency = identity, dependency
        self.cutoff, self.guard_until = cutoff
        self.previous = previous
        self.rows = previous.rows if previous else 0
        self.locations = json.loads(previous.blobs) if previous else []
        self.stamps, self.codes, self.metadata = bytearray(), array("I"), {}
        self.days = set()
        self.metadata_bytes = 0
        self.old_size = previous.size() if previous else 0
        self.allowed = self.codes.itemsize == 4

    def watch(self, rows):
        for row in rows:
            if self.allowed:
                self.record(row)
            yield row

    def record(self, row):
        stamp, blob, origins, rowid = row[0], row[8], row[9], row[10]
        self.allowed = _utc_stamp(stamp, self.days)
        if not self.allowed or stamp >= self.cutoff:
            return
        if blob is not None:
            if len(self.locations) == MAX_BLOBS:
                self.allowed = False
            else:
                self.locations.append([self.rows, rowid, stamp])
            return
        group = (*row[1:8], origins)
        # Python dictionary keys conflate signed zero. Keep the stock path
        # for SQLite values outside the exact compact metadata domain.
        if type(group[3]) is not float or (group[3] == 0.0 and copysign(1, group[3]) < 0):
            self.allowed = False
            return
        index = self.metadata.get(group)
        new_group = index is None
        if new_group:
            if (len(self.metadata) == MAX_METADATA
                    or not all(type(text) is str and len(text) <= 4096 for text in group[:3])
                    or not all(v is None or type(v) is int for v in group[4:7])
                    or not isinstance(origins, str) or len(origins) > 4096):
                self.allowed = False
                return
            try:
                packed = json.dumps(group, ensure_ascii=True, separators=(",", ":"), allow_nan=False)
            except (TypeError, ValueError, OverflowError):
                self.allowed = False
                return
            self.metadata_bytes += len(packed) + 1
            index = self.metadata[group] = len(self.metadata)
        if new_group or self.rows % 512 == 0:
            self.allowed = (self.old_size + len(self.stamps) + len(self.codes)*4 +
                            self.metadata_bytes + len(self.locations)*64 + 256 <= MAX_BYTES)
        if not self.allowed:
            return
        self.stamps.extend(stamp.encode("ascii") + b"\n")
        self.codes.append(index)
        self.rows += 1

    def result(self):
        if not self.allowed or self.rows < MIN_ROWS:
            return None
        blocks = self.previous.blocks if self.previous else ()
        if self.codes:
            if len(blocks) == MAX_BLOCKS:
                return None
            data = json.dumps(list(self.metadata), ensure_ascii=True, separators=(",", ":"), allow_nan=False)
            fields = (bytes(self.stamps), self.codes.tobytes(), data.encode("ascii"))
            blocks += (_Block(*fields, _checksum(*fields)),)
        blobs = json.dumps(self.locations, ensure_ascii=True, separators=(",", ":")).encode("ascii")
        return _Prefix(self.identity, self.dependency, self.cutoff, self.guard_until,
                       self.rows, blocks, blobs, _checksum(blobs))


def _plain_rows(memo):
    for block in memo.blocks:
        if block.checksum != _checksum(block.stamps, block.codes, block.metadata):
            raise _Miss
        dates = block.stamps.decode("ascii").splitlines()
        codes = memoryview(block.codes).cast("I")
        values = json.loads(block.metadata)
        for stamp, index in zip(dates, codes, strict=True):
            meta = values[index]
            yield (stamp, *meta[:7], None, meta[7])


def _older_rows(connection, select, memo):
    places = json.loads(memo.blobs)
    # Only a certified merge can extend an old compressed row. It preserves
    # its rowid and first timestamp. Re-read the bodies and labels by rowid,
    # not by walking the entire old time range to rediscover them.
    keys = json.dumps([place[1] for place in places], separators=(",", ":"))
    blobs = connection.execute(select.format(scan="not indexed",
        where="""where o.timestamp < ? and o.timestamps_blob is not null
                 and o.rowid in (select value from json_each(?))"""), (memo.cutoff, keys)).fetchall()
    if len(blobs) != len(places):
        raise _Miss
    for row, place in zip(blobs, places, strict=True):
        if len(place) != 3 or row[10] != place[1] or row[0] != place[2]:
            raise _Miss
    plain = iter(_plain_rows(memo))
    offset = 0
    for row, (position, _, _) in zip(blobs, places, strict=True):
        if type(position) is not int or not offset <= position <= memo.rows:
            raise _Miss
        for _ in range(position - offset):
            item = next(plain, None)
            if item is None:
                raise _Miss
            yield item
        offset = position
        yield row
    for _ in range(memo.rows - offset):
        item = next(plain, None)
        if item is None:
            raise _Miss
        yield item
    if next(plain, None) is not None:
        raise _Miss


def read(connection, select, merge, *, allow_journal):
    """Return authoritative observations, or None when this path is ineligible."""
    snapshot = _snapshot(connection)
    if snapshot is None:
        if isinstance(connection, ReadOnlyLedgerConnection) and connection.in_transaction:
            clear()
        return None
    identity, dependency = snapshot
    cutoff = _cutoff(connection)
    if cutoff is None:
        clear()
        return None
    with _lock:
        previous = _memo
    if previous is not None and previous.identity == identity:
        unchanged = previous.dependency[2] == dependency[2]
        try:
            # Epoch equality includes the replacement guards. Only a gapless
            # journal strictly beyond the lexical cutoff plus one UTC day
            # can extend a prefix across ordinary writes.
            proven = unchanged or (allow_journal and prefix_unchanged(
                connection, previous.dependency, dependency, previous.guard_until
            ))
            if (proven and cutoff[0] >= previous.cutoff
                    and previous.blob_checksum == _checksum(previous.blobs)):
                return _restore(connection, select, merge, identity, dependency, cutoff, previous)
        except (_Miss, sqlite3.OperationalError, ValueError, TypeError, IndexError):
            # No unverified intermediate result escapes to the caller.
            pass
    builder = _Pack(identity, dependency, cutoff)
    result = merge(builder.watch(connection.execute(select.format(scan="", where=""))))
    _publish(builder.result(), identity, dependency)
    return result


def _restore(connection, select, merge, identity, dependency, cutoff, previous):
    rows = connection.execute(select.format(scan="", where="where o.timestamp >= ?"), (previous.cutoff,))
    if cutoff[0] > previous.cutoff:
        builder = _Pack(identity, dependency, cutoff, previous)
        tail = builder.watch(rows)
    else:
        builder = None
        def checked():
            days = set()
            for row in rows:
                if not _utc_stamp(row[0], days):
                    raise _Miss
                yield row
        tail = checked()
    result = merge(chain(_older_rows(connection, select, previous), tail))
    if builder is not None and not builder.allowed:
        raise _Miss
    if builder is None:
        updated = _Prefix(identity, dependency, previous.cutoff, previous.guard_until,
                          previous.rows, previous.blocks, previous.blobs, previous.blob_checksum)
    else:
        updated = builder.result()
    _publish(updated, identity, dependency)
    return result
