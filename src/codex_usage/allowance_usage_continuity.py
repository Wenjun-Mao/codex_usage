"""Independent priced-usage continuity between allowance publications."""
from dataclasses import dataclass

from codex_usage.dashboard_preparation_tracking import token
from codex_usage.ledger_replacement_guards import usage_guards


TABLE = "allowance_usage_continuity"
PREFIX = TABLE + "_"
INSTALLED_KEY = "allowance_usage_continuity_installed"
TABLE_SQL = (f"CREATE TABLE {TABLE} (epoch text not null, generation integer not null, "
             "published integer not null, earliest_us integer, uncertain integer not null, model_high integer)")


@dataclass(frozen=True, slots=True)
class Receipt:
    epoch: str
    generation: int
    published: int
    earliest_us: int | None
    uncertain: int

    def clean(self):
        return self.generation == self.published and self.earliest_us is None and not self.uncertain

    def marker(self, dependency):
        if dependency is not None:
            return [self.epoch, self.published, dependency[0], dependency[2]]
        return None

    def current(self, publication, dependency):
        return (dependency is not None and self.clean() and publication == self.marker(dependency)
                and type(publication[1]) is int and type(publication[3]) is int)

    def verifies(self, publication, dirty, dependency):
        # A displaced quota association changes the tracking epoch even when
        # the surviving AFTER trigger could only journal a newer observation.
        if (dependency is None or self.uncertain or not isinstance(publication, list)
                or len(publication) != 4 or type(publication[1]) is not int
                or publication[:3] != [self.epoch, self.published, dependency[0]]
                or type(publication[3]) is not int or not 0 <= publication[3] <= dependency[2]
                or (publication[3] != dependency[2] and "quota" not in dirty)):
            return False
        usage = dirty.get("usage")
        if self.generation == self.published:
            return self.clean() and usage is None
        return (self.earliest_us is not None and usage is not None
                and usage[0] <= self.earliest_us / 1_000_000)


def definitions():
    """Watch the exact inputs to priced selection, valuation and tie order."""
    events = (
        ("append", "insert", "ledger_usage_events", "new.timestamp_us", ""),
        ("delete", "delete", "ledger_usage_events", "old.timestamp_us", ""),
        ("event", "update", "ledger_usage_events", "min(old.timestamp_us,new.timestamp_us)", ""),
        ("status", "update of status", "ledger_generations",
         "select min(timestamp_us) from ledger_usage_events where generation_id=old.generation_id",
         "when old.status is not new.status"),
        ("generation_source", "update of source_id", "ledger_generations",
         "select min(timestamp_us) from ledger_usage_events where generation_id=old.generation_id",
         "when old.source_id is not new.source_id"),
        ("model", "update of model_key", "ledger_models",
         "select min(timestamp_us) from ledger_usage_events where model_id=old.model_id",
         "when old.model_key is not new.model_key"),
        ("source", "update of source_key", "ledger_sources",
         """select min(e.timestamp_us) from ledger_usage_events e
            join ledger_generations g using(generation_id) where g.source_id=old.source_id""",
         "when old.source_key is not new.source_key"),
    )
    return {PREFIX + name: f"""CREATE TRIGGER {PREFIX + name} after {event} on {table} {when} begin
        update {TABLE} set generation=generation+1,
            earliest_us=coalesce(min(earliest_us, ({stamp})), earliest_us, ({stamp})),
            uncertain=uncertain or ({stamp}) is null; end"""
        for name, event, table, stamp, when in events} | usage_guards(PREFIX + "replace_", TABLE)


def _installed(connection):
    entries = dict(connection.execute("""select name, sql from sqlite_master
        where (type='table' and name=?) or (type='trigger' and name glob ?)""", (TABLE, PREFIX+"*")))
    table = entries.pop(TABLE, None)
    return table, entries


def _receipt(connection):
    rows = connection.execute(f"select epoch,generation,published,earliest_us,uncertain,model_high from {TABLE}").fetchall()
    if len(rows) != 1:
        return None
    epoch, generation, published, earliest, uncertain, high = rows[0]
    # model_id is the integer primary key. This is one last-key lookup, not
    # a scan of either the usage events or the model catalog.
    latest = connection.execute("select max(model_id) from ledger_models").fetchone()[0]
    if (high is not None and type(high) is not int) or (latest is not None and (high is None or high < latest)):
        return None
    if (isinstance(epoch, str) and epoch and type(generation) is int and type(published) is int
            and 0 <= published <= generation and (earliest is None or type(earliest) is int)
            and type(uncertain) is int and uncertain in (0, 1)):
        return Receipt(epoch, generation, published, earliest, uncertain)
    return None


def read(connection):
    table, triggers = _installed(connection)
    receipt = _receipt(connection) if table == TABLE_SQL and triggers == definitions() else None
    established = table is not None or bool(triggers) or connection.execute(
        "select 1 from ledger_meta where key=?", (INSTALLED_KEY,)).fetchone() is not None
    return established, receipt


def _ensure(connection):
    table, triggers = _installed(connection)
    expected = definitions()
    if table == TABLE_SQL and triggers == expected and _receipt(connection) is not None:
        return
    for name in triggers:
        connection.execute('drop trigger "' + name.replace('"', '""') + '"')
    connection.execute(f"drop table if exists {TABLE}")
    connection.execute(TABLE_SQL)
    # An existing broken tracker may have missed a mutation. A first install
    # takes the same path but publishes immediately in this transaction.
    connection.execute(f"""insert into {TABLE}
        select lower(hex(randomblob(16))),0,0,null,1,max(model_id) from ledger_models""")
    connection.execute("insert or replace into ledger_meta values (?, '1')", (INSTALLED_KEY,))
    for definition in expected.values():
        connection.execute(definition)


def repair_existing_continuity(connection):
    established, receipt = read(connection)
    if not established or receipt is not None:
        return
    connection.execute("begin immediate")
    try:
        _ensure(connection)
        connection.commit()
    except BaseException:
        connection.rollback()
        raise


def publish(connection):
    """Called with the fenced price/window publication, atomically reset the span."""
    _ensure(connection)
    connection.execute(f"update {TABLE} set published=generation, earliest_us=null, uncertain=0")
    receipt = _receipt(connection)
    return receipt.marker(token(connection))
