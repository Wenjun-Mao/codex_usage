//! A schema-5 checkpoint can describe history without tracking speed or partial rows.
mod common;

use anyhow::Result;
use common::*;
use usage_ledger::{migrate, verify_snapshot};

fn legacy(version: i64) -> Result<Fixture> {
    let f = setup();
    append(
        &f.file("rollout-test.jsonl"),
        &[meta("test"), token(100, 1)],
    );
    assert_eq!(f.capture()["file_errors"], 0);
    let db = f.open();
    let guards = db
        .prepare("select name from sqlite_schema where name glob 'codex_writer_*'")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for name in guards {
        db.execute(&format!("drop trigger {name}"), [])?;
    }
    db.execute_batch(
        "delete from ledger_meta where key='accounting_writer_epoch';
         delete from schema_meta where key glob 'native-*';
         update parser_checkpoints set state_json=json_remove(
            state_json,'$.speed_state','$.row_drain');",
    )?;
    db.execute(
        "update ledger_meta set value=? where key='schema_version'",
        [version],
    )?;
    if version == 5 {
        db.execute_batch(
            "drop table ledger_speed_facts; drop table ledger_speed_identities;
             drop table speed_recovery; drop table speed_report_cache; drop table speed_html_cache;
             drop table speed_cache_facts; drop table speed_cache_tools;
             drop table speed_cache_dirty; drop table speed_cache_uncertain_tools;
             update schema_meta set value='10' where key='schema_version'",
        )?;
    }
    Ok(f)
}

#[test]
fn pre_speed_checkpoint_requires_verified_replay_then_resumes() -> Result<()> {
    let f = legacy(5)?;
    let receipt = migrate(&f.path)?.unwrap();
    assert_eq!(verify_snapshot(&receipt)?["schema_version"], 5);
    assert_eq!(f.scalar::<i64>("select is_stale from ledger_sources"), 1);
    assert_eq!(
        f.scalar::<i64>(
            "select count(*) from parser_checkpoints
             where json_type(state_json,'$.speed_state') is null
             and json_type(state_json,'$.row_drain') is null"
        ),
        1
    );
    let repair = f.capture();
    assert_eq!(repair["rebuilt_files"], 1, "{repair}");
    assert_eq!(repair["file_errors"], 0);
    assert_eq!(f.scalar::<i64>("select is_stale from ledger_sources"), 0);
    assert_eq!(f.totals(), [100]);
    assert_eq!(f.capture()["source_bytes_read"], 0);
    append(&f.file("rollout-test.jsonl"), &[token(137, 2)]);
    assert_eq!(f.capture()["files_appended"], 1);
    assert_eq!(f.totals(), [100, 37]);
    assert_eq!(f.capture()["source_bytes_read"], 0);
    Ok(())
}

#[test]
fn missing_speed_fields_do_not_override_unknown_or_conflicting_state() -> Result<()> {
    for (version, change) in [
        (6, "select 1"),
        (
            5,
            "update parser_checkpoints set state_json=json_set(state_json,'$.row_drain',null)",
        ),
        (
            5,
            "update parser_checkpoints set state_json=json_set(state_json,'$.speed_state',json('{}'))",
        ),
        (
            5,
            "update parser_checkpoints set state_json=json_set(state_json,'$.root_metadata.session_id','foreign')",
        ),
        (
            5,
            "update files set error='stale append checkpoint: inconsistent stored generation'",
        ),
    ] {
        let f = legacy(version)?;
        rusqlite::Connection::open(&f.path)?.execute_batch(change)?;
        migrate(&f.path)?;
        assert_eq!(
            f.scalar::<i64>("select count(*) from schema_meta where key glob 'history-upgrade:*'"),
            0,
            "{version}: {change}"
        );
        let result = f.capture();
        assert_eq!(result["rebuilt_files"], 0);
        assert_eq!(result["file_errors"], 1);
        assert_eq!(f.totals(), [100]);
    }
    Ok(())
}

#[test]
fn pre_speed_replay_cannot_publish_a_different_prefix() -> Result<()> {
    let f = legacy(5)?;
    migrate(&f.path)?;
    let path = f.file("rollout-test.jsonl");
    std::fs::remove_file(&path)?;
    append(&path, &[meta("test"), token(900, 1)]);
    let result = f.capture();
    assert_eq!(result["file_errors"], 1);
    assert_eq!(result["rebuilt_files"], 0);
    assert_eq!(f.scalar::<i64>("select is_stale from ledger_sources"), 1);
    assert_eq!(f.totals(), [100]);
    Ok(())
}
