use anyhow::Result;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use usage_ledger::{
    CollectorLock, migrate, open_reader, open_writer, revision, try_lock_refresh, verify_snapshot,
};

fn legacy(root: &Path, version: i64) -> Result<PathBuf> {
    let path = root.join(".codex-usage/usage-ledger.sqlite3");
    let db = open_writer(&path)?;
    db.execute_batch("
        pragma journal_mode=delete;
        insert into ledger_sources values(1,'s','path','dir','active','1','2',100,1,'date',null,0,0,'','');
    ")?;
    db.execute_batch("
        insert into ledger_generations values(1,1,'g',1,'trusted',100,1,'h','b',1,'a','b');
        insert into ledger_projects values(1,'project','test','[]','');
        insert into ledger_tasks values('task','','root','test',1,'','a','b');
        insert into ledger_contexts values(1,'context',1,'','','','','','[]');
        insert into ledger_models values(1,'model');
        insert into ledger_usage_events values(1,1,1,'date',42,'task','turn',1,1,'','root',3,1,1,4,2,7);
        insert into files values('s','path','dir','active',100,1,'a','b',null,0,'task','');
        insert into parser_checkpoints values('s',100,1,1,'1','2','h','b','task','{}');
        insert into rendered_reports values ('old',0,'keep','date','html');")?;
    let guards = db
        .prepare(
            "select name from sqlite_schema where type='trigger' and name glob 'codex_writer_*'",
        )?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for name in guards {
        db.execute(&format!("drop trigger {name}"), [])?;
    }
    db.execute_batch("delete from ledger_meta where key='accounting_writer_epoch'")?;
    db.execute(
        "update ledger_meta set value=? where key='schema_version'",
        [version],
    )?;
    if version < 6 {
        db.execute_batch("
            drop table ledger_speed_facts; drop table ledger_speed_identities;
            drop table speed_recovery; drop table speed_report_cache; drop table speed_html_cache;
            drop index speed_source_activity_idx; drop table speed_cache_facts; drop table speed_cache_tools;
            drop table speed_cache_dirty; drop table speed_cache_uncertain_tools;
            delete from ledger_meta where key like 'speed_%';
            update schema_meta set value='10' where key='schema_version'")?;
    }
    if version < 5 {
        db.execute_batch("drop table credit_observations")?;
    }
    if version < 4 {
        db.execute_batch("drop table allowance_event_costs; drop table allowance_report_cache")?;
    }
    if version < 3 {
        db.execute_batch(
            "drop table quota_provenance; drop table quota_observations;
            drop table quota_reads; drop table quota_recovery; drop table quota_cache;
            update schema_meta set value='9' where key='schema_version';
            update schema_meta set value='7' where key='parser_version'",
        )?;
    }
    if version < 2 {
        db.execute_batch(
            "drop table ledger_image_events; drop table image_operations;
            update schema_meta set value='8' where key='schema_version';
            update schema_meta set value='6' where key='parser_version'",
        )?;
    }
    Ok(path)
}

fn number(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn receipts(path: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in path.parent().unwrap().read_dir()? {
        let receipt = entry?.path().join("snapshot.json");
        if receipt.is_file() {
            found.push(receipt);
        }
    }
    Ok(found)
}

#[test]
fn production_upgrade_and_adoption_share_one_original_snapshot() -> Result<()> {
    for version in 1..=6 {
        let root = tempfile::tempdir()?;
        let path = legacy(root.path(), version)?;
        for _ in 0..2 {
            let owner = CollectorLock::try_acquire(path.parent().unwrap())?.unwrap();
            let (db, _parser) = owner.startup_managed()?;
            assert_eq!(revision(&db)?, 1);
            assert_eq!(
                number(&db, "select total_tokens from ledger_usage_events"),
                7
            );
            assert_eq!(number(&db, "select is_stale from ledger_sources"), 1);
            let saved = receipts(&path)?;
            assert_eq!(saved.len(), 1);
            let facts = verify_snapshot(&saved[0])?;
            assert_eq!(facts["schema_version"], version);
            assert_eq!(facts["ledger_revision"], 0);
            assert_eq!(facts["usage_events"], 1);
        }
    }
    Ok(())
}

#[test]
fn standalone_upgrade_cannot_adopt_a_replacement_under_an_existing_seal() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = legacy(root.path(), 5)?;
    std::fs::write(
        path.with_file_name(usage_ledger::ROLLOUT_RECEIPT),
        "foreign",
    )?;
    let before = std::fs::read(&path)?;
    assert!(migrate(&path).is_err());
    let owner = CollectorLock::try_acquire(path.parent().unwrap())?.unwrap();
    assert!(owner.startup().is_err());
    assert!(owner.startup_managed().is_err());
    assert!(receipts(&path)?.is_empty());
    assert_eq!(std::fs::read(path)?, before);
    Ok(())
}

#[test]
fn failed_production_upgrade_leaves_the_original_contract_and_recovery_evidence() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = legacy(root.path(), 6)?;
    let raw = Connection::open(&path)?;
    raw.execute_batch(
        "update ledger_meta set value='9223372036854775807' where key='ledger_revision'",
    )?;
    let owner = CollectorLock::try_acquire(path.parent().unwrap())?.unwrap();
    assert!(owner.startup_managed().is_err());
    assert_eq!(
        number(
            &raw,
            "select cast(value as int) from ledger_meta where key='schema_version'"
        ),
        6
    );
    assert_eq!(
        number(
            &raw,
            "select count(*) from sqlite_schema
        where name glob 'codex_writer_*' or name glob 'usage_native_v3_*'"
        ),
        0
    );
    assert!(!path.with_file_name(usage_ledger::ROLLOUT_RECEIPT).exists());
    assert_eq!(verify_snapshot(&receipts(&path)?[0])?["schema_version"], 6);
    Ok(())
}

#[test]
fn owned_startup_upgrades_once_and_retains_both_locks_through_recovery() -> Result<()> {
    for version in 1..=6 {
        let root = tempfile::tempdir()?;
        let path = legacy(root.path(), version)?;
        let dir = path.parent().unwrap();
        let owner = CollectorLock::try_acquire(dir)?.unwrap();
        assert!(CollectorLock::try_acquire(dir)?.is_none());
        assert!(migrate(&path).is_err());
        let (db, parser) = owner.startup()?;
        assert!(try_lock_refresh(&path).is_err());
        assert_eq!(revision(&db)?, 1);
        assert_eq!(
            number(&db, "select total_tokens from ledger_usage_events"),
            7
        );
        assert_eq!(number(&db, "select is_stale from ledger_sources"), 1);
        assert!(owner.startup().is_err());
        drop((db, parser));
        assert!(try_lock_refresh(&path).is_ok());
        assert!(CollectorLock::try_acquire(dir)?.is_none());
        drop(owner);
        let second = CollectorLock::try_acquire(dir)?.unwrap();
        drop(second.startup()?);
        let saved = receipts(&path)?;
        assert_eq!(saved.len(), 1);
        let facts = verify_snapshot(&saved[0])?;
        assert_eq!(facts["schema_version"], version);
        assert_eq!(facts["usage_events"], 1);
        assert_eq!(facts["ledger_revision"], 0);
    }
    Ok(())
}

#[test]
fn startup_refuses_contention_or_inconsistent_legacy_before_backup() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = legacy(root.path(), 6)?;
    let dir = path.parent().unwrap();
    let owner = CollectorLock::try_acquire(dir)?.unwrap();
    for name in [
        ".usage-ledger.sqlite3.maintenance.lock",
        ".usage-ledger.sqlite3.refresh.lock",
    ] {
        let file = std::fs::File::create(dir.join(name))?;
        fs2::FileExt::try_lock_exclusive(&file)?;
        assert!(owner.startup().is_err());
        assert!(receipts(&path)?.is_empty());
    }
    let raw = Connection::open(&path)?;
    raw.execute_batch("insert into ledger_meta values ('accounting_writer_epoch','1')")?;
    assert!(owner.startup().is_err());
    assert!(receipts(&path)?.is_empty());
    assert_eq!(
        number(
            &raw,
            "select cast(value as int) from ledger_meta where key='schema_version'"
        ),
        6
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn detached_owner_cannot_upgrade() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = legacy(root.path(), 6)?;
    let dir = path.parent().unwrap();
    let original = CollectorLock::try_acquire(dir)?.unwrap();
    std::fs::rename(dir.join("agent.lock"), dir.join("former.lock"))?;
    let _replacement = CollectorLock::try_acquire(dir)?.unwrap();
    assert!(original.startup().is_err());
    assert!(receipts(&path)?.is_empty());
    Ok(())
}

#[test]
fn each_additive_upgrade_is_backed_up_fenced_and_preserves_events() -> Result<()> {
    for version in 1..=6 {
        let root = tempfile::tempdir()?;
        let path = legacy(root.path(), version)?;
        assert!(open_writer(&path).is_err());
        let old = Connection::open(&path)?;
        assert_eq!(
            number(
                &old,
                "select cast(value as int) from ledger_meta where key='schema_version'"
            ),
            version
        );
        let receipt = migrate(&path)?.unwrap();
        let facts = verify_snapshot(&receipt)?;
        assert_eq!(facts["schema_version"], version);
        assert_eq!(facts["sources"], 1);
        assert_eq!(facts["ledger_revision"], 0);
        assert_eq!(facts["usage_events"], 1);
        assert!(
            old.execute("update ledger_meta set value='1'", [])
                .unwrap_err()
                .to_string()
                .contains("no such function")
        );
        let current = open_writer(&path)?;
        assert_eq!(
            number(
                &current,
                "select total_tokens from ledger_usage_events where event_id=1"
            ),
            7
        );
        assert_eq!(
            number(
                &current,
                "select is_stale from ledger_sources where source_id=1"
            ),
            1
        );
        assert_eq!(
            number(
                &current,
                "select count(*) from schema_meta where key='history-upgrade:s'
            and json_extract(value,'$.disposition')='pending'"
            ),
            1
        );
        assert_eq!(
            number(
                &current,
                "select count(*) from rendered_reports where html='html'"
            ),
            1
        );
        assert_eq!(revision(&current)?, 1);
        drop(current);
        assert_eq!(migrate(&path)?, None);
    }
    Ok(())
}

#[test]
fn owner_parser_and_physical_locks_block_before_backup() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = legacy(root.path(), 6)?;
    let parent = path.parent().unwrap();
    for name in [
        "agent.lock",
        ".usage-ledger.sqlite3.maintenance.lock",
        ".usage-ledger.sqlite3.refresh.lock",
    ] {
        let file = std::fs::File::create(parent.join(name))?;
        fs2::FileExt::try_lock_exclusive(&file)?;
        assert!(migrate(&path).is_err(), "{name}");
        assert!(
            !parent.read_dir()?.any(|e| e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("backup"))
        );
        let mode: String =
            open_reader(&path)?.query_row("pragma journal_mode", [], |r| r.get(0))?;
        assert_eq!(mode, "delete");
    }
    let refresh = try_lock_refresh(&path)?;
    assert!(try_lock_refresh(&path).is_err());
    assert!(migrate(&path).is_err());
    drop(refresh);
    assert!(migrate(&path)?.is_some());
    Ok(())
}

#[test]
fn late_failure_rolls_back_parser_metadata_epoch_and_every_guard() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = legacy(root.path(), 5)?;
    let raw = Connection::open(&path)?;
    raw.execute_batch(
        "update ledger_meta set value='9223372036854775807' where key='ledger_revision'",
    )?;
    assert!(migrate(&path).unwrap_err().to_string().contains("overflow"));
    assert_eq!(
        number(
            &raw,
            "select count(*) from sqlite_schema where name glob 'codex_writer_*'"
        ),
        0
    );
    assert_eq!(
        number(
            &raw,
            "select count(*) from sqlite_schema where name='ledger_speed_facts'"
        ),
        0
    );
    assert_eq!(
        number(
            &raw,
            "select cast(value as int) from schema_meta where key='schema_version'"
        ),
        10
    );
    assert_eq!(
        number(
            &raw,
            "select count(*) from ledger_meta where key='accounting_writer_epoch'"
        ),
        0
    );
    assert_eq!(
        number(
            &raw,
            "select cast(value as int) from ledger_meta where key='schema_version'"
        ),
        5
    );
    raw.execute_batch(
        "update ledger_meta set value='1' where key='ledger_revision';
        update parser_checkpoints set state_json='{\"history_baseline_pending\":false,
        \"history_boundary_digest\":\"digest\",\"root_inline_replay_possible\":true,
        \"history_dependencies\":[],\"root_metadata\":null}'",
    )?;
    migrate(&path)?;
    assert_eq!(revision(&raw)?, 1);
    assert_eq!(number(&raw, "select is_stale from ledger_sources"), 0);
    let mut count = 0;
    for directory in path.parent().unwrap().read_dir()? {
        let receipt = directory?.path().join("snapshot.json");
        if receipt.is_file() {
            assert_eq!(verify_snapshot(&receipt)?["schema_version"], 5);
            count += 1;
        }
    }
    assert_eq!(count, 2);
    Ok(())
}
