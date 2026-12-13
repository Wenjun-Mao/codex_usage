"""One bounded immutable quota preparation, never a connection or mutable report."""
from threading import RLock

from codex_usage.dashboard_preparation_tracking import token
from codex_usage.ledger_snapshot_identity import snapshot_file

# Large raw/pace graphs cost every subsequent GC, including unrelated exports.
# Keep this optional memo small; persistent report and fit caches serve history.
MAX_POINTS = 50_000
_lock = RLock()
_key = None
_raw = None
_series = {}


def identity(connection):
    # A rolled-back writable transaction can later reuse the same generation
    # for different evidence. Only pinned, mode=ro handles may publish memo data.
    source = snapshot_file(connection)
    if source is None:
        return None
    dependency = token(connection)
    if dependency is None:
        return None
    return source, dependency[0], dependency[2]


def load(key):
    with _lock:
        return (_raw, dict(_series)) if key is not None and key == _key else (None, {})


def store(key, raw, series):
    global _key, _raw, _series
    if key is None or not key[0].matches():
        return
    with _lock:
        if len(raw[0]) > MAX_POINTS:
            _key, _raw, _series = None, None, {}
        elif key == _key:
            _series.update(series)
        else:
            _key, _raw, _series = key, raw, dict(series)


def clear():
    global _key, _raw, _series
    with _lock:
        _key, _raw, _series = None, None, {}
