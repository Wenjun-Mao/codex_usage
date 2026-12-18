//! Only disposable tracking is repairable. Never reinstall an epoch guard.
use super::schema::{Catalog, Object, SCHEMA, install, optional_index};
use anyhow::Result;
use rusqlite::Connection;

const DASH: &[&str] = &["dashboard_preparation_", "quota_replacement_guard_"];
const WINDOW: &[&str] = &["allowance_windows_"];
const CONTINUITY: &[&str] = &["allowance_usage_continuity_"];

fn reset(db: &Connection, catalog: &Catalog, objects: &[Object], prefixes: &[&str]) -> Result<()> {
    for name in catalog.triggers(prefixes) {
        db.execute(
            &format!("drop trigger main.\"{}\"", name.replace('"', "\"\"")),
            [],
        )?;
    }
    for obj in objects.iter().filter(|o| o.kind == "table") {
        db.execute(&format!("drop table if exists main.{}", obj.name), [])?;
    }
    install(db, objects)
}

fn dashboard(db: &Connection, catalog: &Catalog) -> Result<()> {
    if catalog.complete(&SCHEMA.dashboard, DASH)
        && db
            .prepare(
                "select count(*) from dashboard_preparation_state having count(*)=1
         and typeof(epoch)='text' and length(epoch)>0 and typeof(generation)='integer'
         and typeof(quota_generation)='integer' and generation>=quota_generation
         and quota_generation>=0",
            )?
            .exists([])?
    {
        return Ok(());
    }
    reset(db, catalog, &SCHEMA.dashboard, DASH)?;
    db.execute(
        "insert into dashboard_preparation_state values (lower(hex(randomblob(16))),0,0)",
        [],
    )?;
    Ok(())
}

fn windows(db: &Connection, catalog: &Catalog, required: bool) -> Result<()> {
    let tracked = SCHEMA.windows.iter().any(|o| catalog.exists(&o.name))
        || !catalog.triggers(WINDOW).is_empty();
    if !tracked && !required {
        return Ok(());
    }
    if catalog.complete(&SCHEMA.windows, WINDOW)
        && db
            .prepare(
                "select count(*) from allowance_window_tracking having count(*)=1 and contract=?1",
            )?
            .exists([&SCHEMA.window_contract])?
    {
        return Ok(());
    }
    reset(db, catalog, &SCHEMA.windows, WINDOW)?;
    if tracked {
        db.execute("delete from allowance_event_costs", [])?;
    }
    db.execute("delete from allowance_report_cache", [])?;
    db.execute(
        "insert into allowance_window_tracking values (?)",
        [&SCHEMA.window_contract],
    )?;
    Ok(())
}

fn continuity(db: &Connection, catalog: &Catalog, required: bool) -> Result<()> {
    if catalog.complete(&SCHEMA.continuity,CONTINUITY) && db.prepare(
        "select count(*) from allowance_usage_continuity having count(*)=1
         and typeof(epoch)='text' and length(epoch)>0
         and typeof(generation)='integer' and typeof(published)='integer'
         and published between 0 and generation
         and typeof(earliest_us) in ('null','integer')
         and typeof(uncertain)='integer' and uncertain in (0,1)
         and typeof(model_high) in ('null','integer')
         and coalesce(model_high >= (select max(model_id) from ledger_models), (select max(model_id) from ledger_models) is null)"
    )?.exists([])? {
        return Ok(());
    }
    if !required
        && !catalog.exists("allowance_usage_continuity")
        && catalog.triggers(CONTINUITY).is_empty()
        && !db
            .prepare("select 1 from ledger_meta where key='allowance_usage_continuity_installed'")?
            .exists([])?
    {
        return Ok(());
    }
    reset(db, catalog, &SCHEMA.continuity, CONTINUITY)?;
    // The first/uncertain receipt cannot certify a clean publication.
    db.execute(
        "insert into allowance_usage_continuity
        select lower(hex(randomblob(16))),0,0,null,1,max(model_id) from ledger_models",
        [],
    )?;
    db.execute(
        "insert or replace into ledger_meta values ('allowance_usage_continuity_installed','1')",
        [],
    )?;
    Ok(())
}

pub(crate) fn prepare(db: &Connection, catalog: &Catalog) -> Result<()> {
    for obj in SCHEMA.base.iter().filter(|o| optional_index(o)) {
        if !catalog.exists(&obj.name) {
            db.execute(&obj.sql, [])?;
        }
    }
    windows(db, catalog, false)?;
    continuity(db, catalog, false)?;
    dashboard(db, catalog)?;
    for obj in &SCHEMA.live {
        if !catalog.exists(&obj.name) {
            db.execute(&obj.sql, [])?;
        }
    }
    Ok(())
}

/// Install the lazy allowance triggers before pricing in a caller-owned write
/// transaction. This does not consume dirty spans or publish a clean receipt.
pub fn ensure_allowance_tracking(db: &Connection) -> Result<()> {
    super::require_writer(db)?;
    let catalog = Catalog::read(db)?;
    catalog.validate(db)?;
    windows(db, &catalog, true)?;
    continuity(db, &catalog, true)
}
