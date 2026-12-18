mod common;
use anyhow::Result;
use common::*;
use rusqlite::Connection;
use serde_json::json;
use std::fs;

#[test]
fn read_only_plan_and_prefix_union_are_idempotent() -> Result<()> {
    let f = Fixture::new()?;
    assert_eq!(f.plan()?["candidates"], json!([]));
    make(&f.editor, "task", &[100])?;
    make(&f.cache, "task", &[100, 75])?;
    let plan = f.plan()?;
    assert!(!f.ledger.exists());
    assert_eq!(plan["importable_generations"], 1);
    assert_eq!(plan["superseding_generations"], 1);
    assert_eq!(plan["candidates"][0]["source_kind"], "VS Code");
    let result = f.run(json!({}))?;
    assert_eq!(result["plan"], plan);
    assert_eq!(result["imported_caches"], 2);
    assert_eq!(f.visible()?, 175);
    let retry = f.run(json!(null))?;
    assert_eq!(retry["skipped_caches"], 2);
    assert_eq!(retry["ledger_changed"], false);
    assert_eq!(retry["ledger_revision"], result["ledger_revision"]);
    assert_eq!(
        f.scalar::<i64>("select count(*) from migration_audit where outcome='completed'")?,
        2
    );
    Ok(())
}

#[test]
fn conflict_and_related_transitions_survive_repeat() -> Result<()> {
    let f = Fixture::new()?;
    for (path, model) in [(&f.cache, "winner"), (&f.editor, "other")] {
        make(path, "task", &[100])?;
        let db = Connection::open(path)?;
        db.execute("update usage_records set model=?", [model])?;
        db.execute(r#"insert into project_transitions values('sibling','demo','Demo',?1,?1,'2026-09-02T10:00:00+00:00',100,'[]','["task"]')"#,[model])?;
    }
    let plan = f.plan()?;
    assert_eq!(plan["requires_precedence"], true);
    assert_eq!(plan["conflicts"][0]["sources"], json!([f.editor, f.cache]));
    assert!(f.run(json!({})).is_err());
    assert!(f.run(json!({"task":"invalid"})).is_err());
    let choice = json!({"task":f.cache});
    f.run(choice.clone())?;
    assert_eq!(f.run(choice)?["ledger_changed"], false);
    assert_eq!(
        f.scalar::<String>("select group_concat(target_key) from ledger_transitions")?,
        "winner"
    );
    assert_eq!(
        f.scalar::<String>("select model_key from ledger_models")?,
        "winner"
    );
    Ok(())
}

#[test]
fn wal_includes_committed_only_and_does_not_touch_source() -> Result<()> {
    let f = Fixture::new()?;
    make(&f.cache, "task", &[100])?;
    let writer = Connection::open(&f.cache)?;
    writer.execute_batch(
        "pragma journal_mode=wal;pragma wal_autocheckpoint=0;
        update usage_records set total_tokens=175,input_tokens=175;
        begin; update usage_records set total_tokens=999,input_tokens=999;",
    )?;
    let wal = f.cache.with_extension("sqlite3-wal");
    let before = (fs::read(&f.cache)?, fs::read(&wal)?);
    assert!(!before.1.is_empty());
    f.run(json!({}))?;
    assert_eq!(before, (fs::read(&f.cache)?, fs::read(&wal)?));
    assert_eq!(f.visible()?, 175);
    writer.execute_batch("rollback")?;
    Ok(())
}

#[test]
fn bad_boundary_rolls_back_all_sources_and_audits_retry() -> Result<()> {
    let f = Fixture::new()?;
    make(&f.editor, "first", &[40])?;
    let raw = make(&f.cache, "second", &[60])?;
    let bytes = fs::read(&raw)?;
    fs::write(&raw, vec![b'x'; bytes.len()])?;
    assert!(
        f.run(json!({}))
            .unwrap_err()
            .to_string()
            .contains("checkpoint")
    );
    for table in [
        "files",
        "ledger_sources",
        "ledger_generations",
        "ledger_usage_events",
    ] {
        assert_eq!(
            f.scalar::<i64>(&format!("select count(*) from {table}"))?,
            0
        );
    }
    assert_eq!(
        f.scalar::<String>("select group_concat(outcome) from migration_audit")?,
        "failed"
    );
    assert_eq!(usage_ledger::revision(&f.db()?)?, 0);
    fs::write(&raw, bytes)?;
    assert_eq!(f.run(json!({}))?["imported_caches"], 2);
    assert_eq!(f.visible()?, 100);
    assert_eq!(
        f.scalar::<i64>("select count(*) from migration_audit where outcome='failed'")?,
        0
    );
    Ok(())
}
