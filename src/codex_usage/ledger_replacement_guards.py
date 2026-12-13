"""Conservative invalidation for SQLite's implicit REPLACE deletions.

A writer (including an older one) may have recursive_triggers disabled.
Its AFTER triggers see the new values but not a conflicting row's deletion.
Detect occupied keys before the change; ignored conflicts may invalidate a
checkpoint, but do not change any authoritative data.
"""


def _trigger(name, operation, table, condition, invalidate):
    return (f"CREATE TRIGGER {name} before {operation} on {table} "
            f"when {condition} begin {invalidate} end")


def quota_guards(prefix, state_table):
    # A provenance key collision describes the very same association. Only
    # rowid can displace an unrelated one. An observation's primary key can
    # also move or discard a blob. An ordinary merged blob already has a
    # conservative journal entry, refined only by the certified writer.
    invalidate = f"update {state_table} set epoch=lower(hex(randomblob(16)));"
    guards = {}
    for table in ("quota_provenance", "quota_observations"):
        occupied = f"exists(select 1 from {table} where rowid=new.rowid)"
        insert = occupied
        update = f"(new.rowid is not old.rowid and {occupied})"
        if table == "quota_observations":
            # Only a real calendar date can relate the lexical plain-row
            # cutoff to an absolute journal second. SQLite can also parse
            # a numeric string (Julian days), with completely different order.
            day = "substr(new.timestamp,1,10)"
            suspect = (f"typeof(new.timestamp)<>'text' or {day} not glob "
                       "'[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]' "
                       f"or date({day},'+0 days') is not {day} or substr(new.timestamp,11,1) not in ('T',' ')")
            insert += f" or {suspect}"
            update += f" or {suspect}"
            existing = "select 1 from quota_observations where observation_key=new.observation_key"
            insert += (f" or (new.timestamps_blob is null and exists({existing} "
                       "and (timestamp is not new.timestamp or timestamps_blob is not null)))")
            update += f" or (new.observation_key is not old.observation_key and exists({existing}))"
        for event, condition in (("insert", insert), ("update", update)):
            name = f"{prefix}{table}_{event}"
            guards[name] = _trigger(name, event, table, condition, invalidate)
    return guards


def usage_guards(prefix, receipt_table):
    invalidate = f"update {receipt_table} set generation=generation+1, uncertain=1;"
    guards = {}
    for table, natural in (
        ("ledger_usage_events", "generation_id=new.generation_id and source_record_index=new.source_record_index"),
        ("ledger_generations", "source_id=new.source_id and (generation_key=new.generation_key "
                               "or generation_number=new.generation_number)"),
    ):
        for event in ("insert", "update"):
            other = " and rowid<>old.rowid" if event == "update" else ""
            conflict = f"exists(select 1 from {table} where (rowid=new.rowid or ({natural})){other})"
            name = f"{prefix}{table}_{event}"
            guards[name] = _trigger(name, event, table, conflict, invalidate)
    # A deferred transaction can displace a different row by unique key,
    # then reuse its id without updating that row's price or tie key. Check
    # for surviving references AFTER insertion, so ordinary INSERT OR IGNORE
    # of a known model neither scans events nor invalidates its prices.
    name = f"{prefix}ledger_sources_insert"
    guards[name] = (f"CREATE TRIGGER {name} after insert on ledger_sources "
                    f"when exists(select 1 from ledger_generations where source_id=new.source_id) "
                    f"begin {invalidate} end")
    # There is no model_id index on usage events. Unlike a source lookup,
    # scanning for a reused id here would read all history for a new model.
    name = f"{prefix}ledger_models_insert"
    guards[name] = f"""CREATE TRIGGER {name} after insert on ledger_models begin
        update {receipt_table} set generation=generation+1, uncertain=1 where new.model_id<=model_high;
        update {receipt_table} set model_high=new.model_id where model_high is null or new.model_id>model_high;
        end"""
    for table in ("ledger_models", "ledger_sources", "ledger_generations"):
        name = f"{prefix}{table}_move"
        guards[name] = _trigger(name, "update", table, "new.rowid is not old.rowid", invalidate)
    return guards
