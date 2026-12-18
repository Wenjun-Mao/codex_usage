use anyhow::Result;
use rusqlite::{Connection, functions::FunctionFlags};
use usage_ledger::{advance, ensure_allowance_tracking, open_reader, open_writer, revision};

fn count(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn all_protected_dml_requires_connection_authority() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("ledger");
    let db = open_writer(&path)?;
    let old = Connection::open(&path)?;
    let mut names = old.prepare(
        "select distinct tbl_name from sqlite_schema
        where type='trigger' and name glob 'codex_writer_*' order by tbl_name",
    )?;
    let tables = names
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert_eq!(tables.len(), 41);
    for table in tables {
        let column: String =
            db.query_row(&format!("pragma table_info({table})"), [], |r| r.get(1))?;
        for sql in [
            format!("insert into {table} select * from {table} where 0"),
            format!("update {table} set {column}={column} where 0"),
            format!("delete from {table} where 0"),
        ] {
            let error = old.execute(&sql, []).unwrap_err().to_string();
            assert!(
                error.contains("no such function: codex_usage_writer_epoch"),
                "{sql} {error}"
            );
            assert_eq!(db.execute(&sql, [])?, 0);
        }
    }
    old.create_scalar_function(
        "codex_usage_writer_epoch",
        0,
        FunctionFlags::SQLITE_UTF8,
        |_| Ok(2),
    )?;
    assert!(
        old.execute("update ledger_meta set value='99'", [])
            .unwrap_err()
            .to_string()
            .contains("unsupported Codex Usage ledger writer epoch")
    );
    assert_eq!(revision(&db)?, 0);
    Ok(())
}

#[test]
fn refusals_leave_existing_database_and_journal_mode_untouched() -> Result<()> {
    let root = tempfile::tempdir()?;
    for (i,damage) in [
        "drop trigger codex_writer_ledger_meta_update",
        "drop trigger codex_writer_ledger_meta_update;
         create trigger codex_writer_ledger_meta_update before update on ledger_meta begin select 1; end",
        "create trigger codex_writer_extra before insert on ledger_meta begin select 1; end",
        "create trigger dashboard_preparation_fake after delete on allowance_report_cache
            begin delete from ledger_models; end",
        "update ledger_meta set value='0' where key='accounting_writer_epoch'",
        "update ledger_meta set value='8' where key='schema_version'",
        "update ledger_meta set value='07' where key='schema_version'",
        "update ledger_meta set value='6' where key='schema_version'",
        "delete from ledger_meta where key='ledger_revision'",
        "delete from ledger_meta where key='schema_version'",
        "drop table ledger_meta",
        "update schema_meta set value='9' where key='parser_version'",
        "drop table schema_meta",
        "alter table storage_files add column extra text",
        "drop index image_operations_task_idx",
        "drop table ledger_speed_identities",
    ].iter().enumerate() {
        let path = root.path().join(format!("{i}.db"));
        let db=open_writer(&path)?;
        db.execute_batch("pragma journal_mode=delete; insert into ledger_models values(1,'keep')")?;
        db.execute_batch(damage)?;
        drop(db);
        let before=std::fs::read(&path)?;
        assert!(open_writer(&path).is_err(),"{damage}");
        assert!(usage_ledger::migrate(&path).is_err(),"{damage}");
        assert_eq!(std::fs::read(&path)?,before);
        let reader=open_reader(&path)?;
        assert_eq!(count(&reader,"select count(*) from ledger_models"),1);
        let mode:String=reader.query_row("pragma journal_mode",[],|r|r.get(0))?;
        assert_eq!(mode,"delete");
    }
    let foreign = root.path().join("standalone-cache");
    Connection::open(&foreign)?.execute_batch("create table schema_meta(key,value)")?;
    let before = std::fs::read(&foreign)?;
    assert!(open_writer(&foreign).is_err());
    assert_eq!(std::fs::read(&foreign)?, before);
    assert!(
        !root.path().read_dir()?.any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("backup"))
    );
    Ok(())
}

#[test]
fn lazy_tracking_survives_reopen_and_repairs_only_disposable_state() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("ledger");
    let mut db = open_writer(&path)?;
    assert!(ensure_allowance_tracking(&db).is_err());
    let tx = db.transaction()?;
    ensure_allowance_tracking(&tx)?;
    tx.execute_batch(
        "
        update allowance_usage_continuity set uncertain=0;
        insert into ledger_models values (4,'model');
        insert into allowance_report_cache values (0,'p',1,'{}');
        insert into quota_observations values('q','2026-02-01T00:00:00Z','2026-02-01T00:00:00Z',
            1,'demo','primary','plus',10,300,null,null,null);
        insert into quota_provenance values ('q','test','live');",
    )?;
    tx.commit()?;
    let epochs = |db: &Connection| {
        db.query_row(
        "select d.epoch,c.epoch from dashboard_preparation_state d, allowance_usage_continuity c",[],
        |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))
    };
    let before = epochs(&db)?;
    drop(db);
    let db = open_writer(&path)?;
    assert_eq!(epochs(&db)?, before);
    assert_eq!(
        count(
            &db,
            "select count(*) from allowance_window_dirty where kind='quota'"
        ),
        1
    );
    assert_eq!(
        count(
            &db,
            "select quota_generation from dashboard_preparation_state"
        ),
        2
    );
    assert_eq!(
        count(
            &db,
            "select count(*) from dashboard_preparation_quota_changes"
        ),
        2
    );
    db.execute_batch(
        "
        drop trigger allowance_windows_usage_insert;
        drop trigger quota_replacement_guard_quota_observations_insert;
        update allowance_usage_continuity set model_high=2;",
    )?;
    drop(db);
    let db = open_writer(&path)?;
    let after = epochs(&db)?;
    assert_ne!(after.0, before.0);
    assert_ne!(after.1, before.1);
    assert_eq!(
        count(&db, "select uncertain from allowance_usage_continuity"),
        1
    );
    assert_eq!(count(&db, "select count(*) from allowance_report_cache"), 0);
    assert_eq!(count(&db, "select count(*) from quota_observations"), 1);
    assert_eq!(
        count(&db, "select model_high from allowance_usage_continuity"),
        4
    );
    db.execute_batch("update quota_observations set timestamp='2460000.0'")?;
    assert_ne!(epochs(&db)?.0, after.0);
    Ok(())
}

#[test]
fn revision_rejects_bad_text_and_overflow() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = open_writer(&root.path().join("db"))?;
    for bad in [
        "-1",
        "01",
        "1.0",
        "x",
        "9223372036854775808",
        "9223372036854775807",
    ] {
        let tx = db.transaction()?;
        tx.execute(
            "update ledger_meta set value=? where key='ledger_revision'",
            [bad],
        )?;
        assert!(advance(&tx).is_err());
        tx.rollback()?;
    }
    assert_eq!(revision(&db)?, 0);
    Ok(())
}
