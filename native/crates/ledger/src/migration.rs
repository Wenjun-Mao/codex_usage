//! Quiescent, additive writer upgrade. Ordinary opens never invoke migration.
use super::{admission::Lease, advance, connect, enable_wal, file_identity, maintenance, privacy};
use super::{
    schema::{self, Catalog, Object, SCHEMA},
    snapshot::{self, Facts},
    tracking,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, TransactionBehavior};
use std::path::{Path, PathBuf};

fn additive(obj: &Object, version: i64, parser: i64) -> bool {
    if schema::optional_index(obj) || obj.name.starts_with("speed_cache_") {
        return true;
    }
    match obj.table.as_str() {
        "image_operations" => parser == 8,
        "quota_cache" => parser <= 9,
        "ledger_image_events" => version < 2,
        "quota_reads" | "quota_observations" | "quota_provenance" | "quota_recovery" => version < 3,
        "allowance_event_costs" | "allowance_report_cache" => version < 4,
        "credit_observations" => version < 5,
        "ledger_speed_facts"
        | "ledger_speed_identities"
        | "speed_recovery"
        | "speed_report_cache"
        | "speed_html_cache" => version < 6,
        _ => obj.name == "speed_source_activity_idx" && version < 6,
    }
}

fn legacy(db: &Connection, catalog: &Catalog, version: i64) -> Result<()> {
    ensure!(
        (1..7).contains(&version) && catalog.version(db)? == version,
        "legacy schema changed"
    );
    ensure!(
        catalog.triggers(&["codex_writer_"]).is_empty()
            && !super::rollout::adopted(db, catalog)?
            && !db
                .prepare("select 1 from ledger_meta where key='accounting_writer_epoch'")?
                .exists([])?,
        "legacy ledger has inconsistent writer-contract metadata"
    );
    catalog.validate_triggers()?;
    let (cache, parser) = schema::parser_versions(db)?;
    ensure!(
        matches!(
            (cache.as_str(), parser.as_str()),
            ("8", "6") | ("9", "7") | ("10", "8") | ("11", "8")
        ),
        "unsupported legacy parser; refusing cache reset"
    );
    let cache = cache.parse()?;
    for obj in &SCHEMA.base {
        ensure!(
            catalog.matches(obj) || (!catalog.exists(&obj.name) && additive(obj, version, cache)),
            "incompatible legacy object: {}",
            obj.name
        );
    }
    schema::validate_roles(db)
}

fn seed_discovery(db: &Connection, previous_version: i64) -> Result<()> {
    // Pre-speed writers could already encode history, but have neither of
    // the speed/drain fields required for resume. Request guarded replay;
    // never invent an empty parser state or clear an existing diagnostic.
    let pending = format!(
        "select f.file_key from files f join parser_checkpoints p using(file_key)
        where case when not coalesce(({}),0) then 1
             when ?1 < 6 and f.error='' then
                json_type(p.state_json,'$.speed_state') is null
                and json_type(p.state_json,'$.row_drain') is null
                and json_extract(p.state_json,'$.root_session_id')=p.session_id
                and json_extract(p.state_json,'$.root_metadata.session_id')=p.session_id
             else 0 end",
        SCHEMA.history_contract
    );
    let keys = db
        .prepare(&pending)?
        .query_map([previous_version], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if keys.is_empty() {
        return Ok(());
    }
    let mut decision = db.prepare(
        "insert or replace into schema_meta(key,value) values ('history-upgrade:'||?1,?2)",
    )?;
    let mut files = db.prepare(
        "update files set error='stale append checkpoint: accounting_upgrade_discovery_pending'
        where file_key=?1 and (error='' or error like 'stale append checkpoint:%')",
    )?;
    let mut sources = db.prepare(
        "update ledger_sources set is_stale=1,
        stale_reason=(select error from files where file_key=?1),
        error=(select error from files where file_key=?1) where source_key=?1",
    )?;
    let value = r#"{"attempt": 0, "diagnostic": "writer_upgrade_discovery_required", "disposition": "pending", "reason": "budget", "version": 1}"#;
    for key in &keys {
        decision.execute([key.as_str(), value])?;
        files.execute([key])?;
        sources.execute([key])?;
    }
    advance(db)?;
    Ok(())
}

pub(super) fn data_version(db: &Connection) -> Result<i64> {
    Ok(db.query_row("pragma main.data_version", [], |r| r.get(0))?)
}

pub(super) fn install(db: &Connection, facts: &Facts, version_before: i64) -> Result<()> {
    ensure!(
        !db.is_autocommit() && data_version(db)? == version_before && Facts::read(db)? == *facts,
        "usage ledger changed after its verified migration backup"
    );
    let catalog = Catalog::read(db)?;
    if facts.schema_version == super::SCHEMA_VERSION {
        return catalog.validate(db);
    }
    legacy(db, &catalog, facts.schema_version)?;
    for obj in &SCHEMA.base {
        if !catalog.exists(&obj.name) {
            db.execute(&obj.sql, [])?;
        }
    }
    db.execute_batch(
        "
        update schema_meta set value='11' where key='schema_version';
        update schema_meta set value='8' where key='parser_version';
        insert or ignore into ledger_meta values ('speed_revision','0');
        insert or ignore into ledger_meta values ('speed_metric_version','1');
        update ledger_meta set value='7' where key='schema_version';
        insert into ledger_meta values ('accounting_writer_epoch','1');",
    )?;
    schema::install(db, &SCHEMA.guards)?;
    let catalog = Catalog::read(db)?;
    catalog.validate(db)?;
    tracking::prepare(db, &catalog)?;
    seed_discovery(db, facts.schema_version)?;
    Ok(())
}

/// Upgrade a supported legacy ledger while the collector and parser are stopped.
/// Returns the private pre-upgrade receipt, or None if schema 7 already validates.
/// Never borrows a running agent's lock or retries a failed backup comparison.
pub fn migrate(path: &Path) -> Result<Option<PathBuf>> {
    let path = privacy::canonical(path, false)?;
    snapshot::refuse_recovery_writer(&path)?;
    let _lease = Lease::acquire(&path, true);
    super::rollout::check_unmanaged(&path)?;
    let source = inspect(&path, false)?;
    if source.version == super::SCHEMA_VERSION {
        return Ok(None);
    }
    let parent = path.parent().unwrap();
    let managed = path
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("usage-ledger.sqlite3"))
        && parent
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(".codex-usage"));
    let _agent = if managed {
        Some(
            maintenance::try_lock(&parent.join("agent.lock"))?
                .context("migration requires stopped collector")?,
        )
    } else {
        None
    };
    let parser = maintenance::try_lock_refresh(&path)?;
    upgrade(&path, source, || {
        if let Some(lock) = &_agent {
            privacy::secure_lock(&parent.join("agent.lock"), lock)?;
        }
        parser.verify(&path)
    })
    .map(Some)
}

pub(super) struct Source {
    pub version: i64,
    pub identity: String,
}

/// The released collector can enable WAL before its first schema transaction.
/// Only managed adoption can initialize that file. Check the SQLite view and
/// physical extent both read-only and again under BEGIN IMMEDIATE.
pub(super) fn require_pristine(db: &Connection, path: &Path) -> Result<()> {
    // BEGIN IMMEDIATE may allocate page one and start a rollback journal for
    // a zero-byte file. check_files already rejected orphan sidecars there.
    let bytes = i64::try_from(path.metadata()?.len())?;
    let empty: bool = db.query_row(
        "select not exists(select 1 from main.sqlite_schema)
            and schema_version=0 and user_version=0 and application_id=0
            and page_count<=1 and (?1=0 or page_count*page_size=?1) and freelist_count=0
         from pragma_schema_version, pragma_user_version, pragma_application_id,
              pragma_page_count, pragma_page_size, pragma_freelist_count",
        [bytes],
        |r| r.get(0),
    )?;
    ensure!(empty, "not a pristine SQLite ledger");
    if bytes > 0 {
        for suffix in ["-wal", "-journal"] {
            ensure!(
                privacy::inspect(&privacy::sidecar(path, suffix), false)?
                    .is_none_or(|s| s.len() == 0),
                "unexpected data beside empty ledger"
            );
        }
    }
    let check: String = db.query_row("pragma main.quick_check(1)", [], |r| r.get(0))?;
    ensure!(check == "ok", "empty ledger failed SQLite quick_check");
    Ok(())
}

pub(super) fn inspect(path: &Path, allow_pristine: bool) -> Result<Source> {
    let probe = connect(path, false)?;
    let tx = probe.unchecked_transaction()?;
    let catalog = Catalog::read(&tx)?;
    let version = catalog.version(&tx)?;
    if version == 0 && allow_pristine {
        require_pristine(&tx, path)?;
    } else if version == super::SCHEMA_VERSION {
        catalog.validate(&tx)?;
    } else {
        legacy(&tx, &catalog, version)?;
    }
    Ok(Source {
        version,
        identity: file_identity(&tx)?,
    })
}

pub(super) fn prepare_startup(path: &Path, verify: &dyn Fn() -> Result<()>) -> Result<String> {
    let source = inspect(path, false)?;
    if source.version == super::SCHEMA_VERSION {
        return Ok(source.identity);
    }
    let identity = source.identity.clone();
    upgrade(path, source, verify)?;
    Ok(identity)
}

// Both entry points hold admission and the refresh lock. Never reset the
// data_version baseline during the backup or retry a failed comparison.
fn upgrade(
    path: &Path,
    Source { version, identity }: Source,
    verify_owner: impl Fn() -> Result<()>,
) -> Result<PathBuf> {
    let parent = path.parent().context("missing ledger directory")?;
    let physical = maintenance::physical_lock(path)?.context("physical maintenance is busy")?;
    verify_owner()?;
    privacy::mkdir(parent, true)?;
    privacy::check_files(path, true)?;
    let mut db = connect(path, true)?;
    ensure!(file_identity(&db)? == identity, "migration source replaced");
    let before = data_version(&db)?;
    legacy(&db, &Catalog::read(&db)?, version)?;
    let backup = snapshot::backup(path, version)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    verify_owner()?;
    ensure!(file_identity(&tx)? == identity, "migration source replaced");
    install(&tx, &backup.facts, before)?;
    verify_owner()?;
    maintenance::verify_physical(path, &physical)?;
    ensure!(file_identity(&tx)? == identity, "migration source replaced");
    tx.commit()?;
    enable_wal(&db).context("ledger migration committed; WAL configuration failed")?;
    db.close().map_err(|(_, error)| error)?;
    privacy::check_files(path, true)?;
    Ok(backup.receipt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn even_an_unrevisioned_late_commit_invalidates_the_verified_snapshot() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("db");
        let mut db = crate::open_writer(&path)?;
        let path = privacy::canonical(&path, false)?;
        let guards = db
            .prepare("select name from sqlite_schema where name glob 'codex_writer_*'")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for name in guards {
            db.execute(&format!("drop trigger {name}"), [])?;
        }
        db.execute_batch(
            "delete from ledger_meta where key='accounting_writer_epoch';
            update ledger_meta set value='6' where key='schema_version'",
        )?;
        let before = data_version(&db)?;
        let facts = snapshot::backup(&path, 6)?.facts;
        let obsolete = Connection::open(&path)?;
        obsolete.execute("insert into ledger_models values(1,'unrevisioned')", [])?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        assert_eq!(Facts::read(&tx)?, facts);
        assert!(
            install(&tx, &facts, before)
                .unwrap_err()
                .to_string()
                .contains("changed after")
        );
        tx.rollback()?;
        assert_eq!(Catalog::read(&db)?.version(&db)?, 6);
        Ok(())
    }
}
