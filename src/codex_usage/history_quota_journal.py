"""Bounded independent quota mutation certificates for structural prefix reuse."""
import sqlite3
from datetime import datetime

TABLE = "dashboard_preparation_quota_changes"
TABLE_SQL = f"CREATE TABLE {TABLE} (generation integer primary key, start real not null)"
LIMIT = 4096


def _start(row):
    # Blobs can contain mixed-offset timestamps outside their lexical endpoints.
    return (f"case when {row}.timestamps_blob is not null then -1e300 else min("
            f"coalesce(cast(strftime('%s', {row}.timestamp) as real)-1, -1e300), "
            f"coalesce(cast(strftime('%s', {row}.last_timestamp) as real)-1, -1e300)) end")


def mutation_sql(table, event, state_table):
    if table not in ("quota_observations", "quota_provenance"):
        return ""
    rows = ("old", "new") if event == "update" else ("old",) if event == "delete" else ("new",)
    if table == "quota_observations":
        expressions = [_start(row) for row in rows]
    else:
        expressions = [f"coalesce((select {_start('o')} from quota_observations o "
                       f"where observation_key={row}.observation_key), -1e300)" for row in rows]
    start = expressions[0] if len(expressions) == 1 else "min(" + ",".join(expressions) + ")"
    return (f"insert into {TABLE} select quota_generation, {start} from {state_table}; "
            f"delete from {TABLE} where generation <= (select quota_generation-{LIMIT} from {state_table});")


def prefix_unchanged(connection, previous, current, end):
    """Gaps, rollback/repair epochs and backwards edits all fail closed."""
    if (not isinstance(previous, (tuple, list)) or len(previous) != 3 or current is None
            or previous[0] != current[0] or type(previous[2]) is not int
            or not 0 <= current[2] - previous[2] <= LIMIT):
        return False
    if previous[2] == current[2]:
        return True
    first = earliest_change(connection, previous[2], current[2])
    return first is not None and first > end


def earliest_change(connection, previous, current):
    """Return a lower bound only when every expected receipt is present."""
    if not 0 < current - previous <= LIMIT:
        return None
    row = connection.execute(f"select count(*), min(start) from {TABLE} "
        "where generation > ? and generation <= ? and typeof(start) in ('real','integer') "
        "and start between -1e300 and 1e300", (previous, current)).fetchone()
    return row[1] if row[0] == current - previous else None


def earliest_append(additions):
    """A mixed-offset blob is safe only when the writer has inspected each addition."""
    try:
        stamps = [datetime.fromisoformat(value) for value in additions]
        if stamps and all(stamp.utcoffset() is not None for stamp in stamps):
            return min(stamp.timestamp() for stamp in stamps) - 1
    except (TypeError, ValueError, OSError, OverflowError):
        pass
    return None


def generation(connection):
    from codex_usage.dashboard_preparation_tracking import TABLE as STATE_TABLE
    try:
        row = connection.execute(f"select quota_generation from {STATE_TABLE}").fetchone()
    except sqlite3.OperationalError as error:
        if "no such table" not in str(error):
            raise
        return None
    return row[0] if row is not None and type(row[0]) is int else None


def certify_current_change(connection, start, previous_generation):
    """Refine the immediately preceding conservative trigger in this transaction."""
    if start is None or previous_generation is None:
        return
    from codex_usage.dashboard_preparation_tracking import TABLE as STATE_TABLE
    try:
        connection.execute(f"""update {TABLE} set start=? where generation=?
            and generation=(select quota_generation from {STATE_TABLE})""", (start, previous_generation + 1))
    except sqlite3.OperationalError as error:
        if "no such table" not in str(error):
            raise
