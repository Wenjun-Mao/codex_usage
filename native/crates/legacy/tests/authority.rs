mod common;
use anyhow::Result;
use common::*;
use rusqlite::Connection;
use serde_json::json;
use std::fs;

#[test]
fn protected_authority_cannot_be_displaced_by_precedence() -> Result<()> {
    let f = Fixture::new()?;
    make(&f.cache, "task", &[100])?;
    f.run(json!({}))?;
    let prior = f.scalar::<String>("select path from files")?;
    make(&f.editor, "task", &[55])?;
    f.db()?.execute(
        "insert into schema_meta values('retained-accounting:task',?)",
        [json!({"members":[{"key":"task"}]}).to_string()],
    )?;
    assert!(f.run(json!({"task":f.editor})).is_err());
    assert_eq!(f.scalar::<String>("select path from files")?, prior);
    assert_eq!(f.visible()?, 100);
    Ok(())
}

#[test]
fn audited_copy_can_repair_a_missing_index_without_duplication() -> Result<()> {
    let f = Fixture::new()?;
    let raw = make(&f.cache, "task", &[15, 20])?;
    f.run(json!({}))?;
    f.db()?.execute(
        "delete from ledger_usage_events where source_record_index=0",
        [],
    )?;
    let original = fs::read(&raw)?;
    fs::write(&raw, "x")?;
    assert!(f.run(json!({})).is_err());
    assert_eq!(f.visible()?, 20);
    fs::write(&raw, original)?;
    let repair = f.run(json!({}))?;
    assert_eq!(repair["skipped_caches"], 1);
    assert_eq!(repair["ledger_changed"], true);
    assert_eq!(f.visible()?, 35);
    assert_eq!(f.run(json!({}))?["ledger_changed"], false);
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_generations")?,
        1
    );
    Ok(())
}

#[test]
fn extension_preserves_occurrence_but_override_supersedes() -> Result<()> {
    let f = Fixture::new()?;
    make(&f.cache, "task", &[10])?;
    f.run(json!({}))?;
    let db = Connection::open(&f.cache)?;
    db.execute_batch(
        "insert into usage_records select file_key,file_path,1,timestamp,timestamp_us,session_id,
        turn_id,model,effort,collaboration_mode,project_key,project_label,project_aliases_json,cwd,
        git_repository_url,git_branch,parent_thread_id,usage_role,20,0,0,0,0,20 from usage_records;
        update parser_checkpoints set next_record_index=2",
    )?;
    drop(db);
    assert_eq!(f.run(json!({}))?["plan"]["superseding_generations"], 1);
    assert_eq!(f.visible()?, 30);
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_generations")?,
        1
    );
    make(&f.editor, "task", &[60])?;
    let plan = f.plan()?;
    assert_eq!(
        plan["conflicts"][0]["sources"],
        json!([f.ledger, f.editor, f.cache])
    );
    assert!(f.run(json!({})).is_err());
    assert_eq!(f.visible()?, 30);
    f.run(json!({"task":f.editor}))?;
    assert_eq!(f.visible()?, 60);
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_generations where status='superseded'")?,
        1
    );
    assert_eq!(
        f.scalar::<i64>("select generation_number from ledger_generations where status='trusted'")?,
        2
    );
    Ok(())
}

#[test]
fn evidence_prefix_offset_and_metadata_conflict() -> Result<()> {
    let f = Fixture::new()?;
    make(&f.editor, "task", &[])?;
    make(&f.cache, "task", &[])?;
    assert_eq!(f.plan()?["identical_generations"], 1);
    let edit = |sql: &str| -> Result<()> {
        Connection::open(&f.cache)?.execute_batch(sql)?;
        Ok(())
    };
    edit("update parser_checkpoints set byte_offset=byte_offset+1")?;
    assert_eq!(f.plan()?["superseding_generations"], 1);
    edit(
        "update parser_checkpoints set byte_offset=byte_offset-1;
        update session_metadata set cwd='elsewhere'",
    )?;
    assert_eq!(f.plan()?["requires_precedence"], true);
    edit(
        "update session_metadata set cwd=null;
        insert into transition_candidates values('task',0,'when',0,'task','one','test')",
    )?;
    assert_eq!(f.plan()?["superseding_generations"], 1);
    Connection::open(&f.editor)?.execute(
        "insert into transition_candidates values('task',0,'when',0,'task','two','test')",
        [],
    )?;
    assert_eq!(f.plan()?["requires_precedence"], true);
    Ok(())
}

#[test]
fn invalid_transition_ids_and_sparse_usage_abort_before_publication() -> Result<()> {
    let f = Fixture::new()?;
    make(&f.cache, "task", &[1])?;
    Connection::open(&f.cache)?.execute(
        "insert into project_transitions values('task','','','','','',100,'[]','[5]')",
        [],
    )?;
    assert!(f.run(json!({})).is_err());
    Connection::open(&f.cache)?
        .execute_batch("delete from project_transitions;update usage_records set record_index=2")?;
    assert!(f.run(json!({})).is_err());
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_usage_events")?,
        0
    );
    assert_eq!(
        f.scalar::<i64>("select count(*) from migration_audit where outcome='failed'")?,
        2
    );
    Ok(())
}

#[test]
fn missing_history_retains_parser_rows_without_fresh_authority() -> Result<()> {
    let f = Fixture::new()?;
    let raw = make(&f.cache, "task", &[100])?;
    Connection::open(&f.cache)?
        .execute_batch("update files set is_missing=1;update session_metadata set is_missing=1")?;
    fs::remove_file(raw)?;
    f.run(json!({}))?;
    assert_eq!(f.scalar::<i64>("select count(*) from usage_records")?, 1);
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_generations")?,
        0
    );
    assert_eq!(f.run(json!({}))?["ledger_changed"], false);
    Ok(())
}
