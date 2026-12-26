#[path = "../../crates/ingest/tests/common/mod.rs"]
mod common;

#[cfg(feature = "marketplace")]
mod idle;

use super::{Audit, Capture, diagnostics, write_audit};
use anyhow::{Context, Result, anyhow};
use common::{Fixture, append, meta, setup, token};
use rusqlite::{Connection, ffi, functions::FunctionFlags};
use serde_json::{Value, json};
use std::{io, time::Instant};

const PRIVATE: &str = "SELECT /private/canary.jsonl Authorization: Bearer synthetic-secret";
const FAILED: &str = "Native capture failed during usage ingestion";

// Exercise real run admission, ingestion and completion without starting a
// service or probing a home. Drop any competing writer before recording the result.
fn attempt<T>(
    f: &Fixture,
    kind: &str,
    arrange: impl FnOnce(&Connection) -> Result<T>,
) -> Result<Value> {
    let started = Instant::now();
    let _refresh = usage_ledger::try_lock_refresh(&f.path)?;
    let mut run = Capture::begin(&f.path, kind)?;
    run.step = "usage ingestion";
    let result = {
        let mut db = run.db(&f.path)?;
        let _hold = arrange(&db)?;
        usage_ingest::capture(&mut db, &f.home, false)
            .map(|stats| run.stats = stats)
            .context(PRIVATE)
    };
    let reply = run.finish(&f.path, result, started)?;
    let text = reply.to_string();
    for forbidden in ["canary", "synthetic-secret", "SELECT", "capture_diagnostic"] {
        assert!(!text.contains(forbidden));
    }
    Ok(reply)
}

fn recorded(f: &Fixture, reply: &Value) -> Result<Value> {
    let db = usage_ledger::open_reader(&f.path)?;
    let (outcome, stats, error): (String, String, String) = db.query_row(
        "select outcome,stats_json,error from capture_runs where run_id=? and completed_at is not null",
        [reply["run_id"].as_i64().unwrap()],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(reply["outcome"], outcome);
    assert_eq!(reply["error"], error);
    assert_eq!(reply["status"]["last_capture_error"], error);
    Ok(serde_json::from_str(&stats)?)
}

#[test]
fn pinned_source_change_rolls_back_both_files_then_recovers_once() -> Result<()> {
    let f = setup();
    let a = f.file("canary.jsonl");
    let b = f.file("other.jsonl");
    append(&a, &[meta("canary"), token(100, 1)]);
    append(&b, &[meta("other"), token(100, 1)]);
    f.capture();
    let revision = f.revision();
    let offsets = || f.scalar::<i64>("select sum(byte_offset) from parser_checkpoints");
    let before = offsets();
    append(&a, &[token(200, 2)]);
    append(&b, &[token(200, 2)]);

    let failed = attempt(&f, "baseline", |db| {
        // After both sets of facts are written, before the final stamp checks.
        db.create_scalar_function("append_row", 0, FunctionFlags::SQLITE_UTF8, move |_| {
            append(&a, &[token(300, 3)]);
            Ok(0)
        })?;
        db.execute_batch(
            "create temp trigger collision after update on ledger_meta
             when new.key='ledger_revision' begin select append_row(); end",
        )?;
        Ok(())
    })?;
    assert_eq!(failed["outcome"], "failed");
    assert_eq!(failed["error"], FAILED);
    assert_eq!(failed["stats"], json!({}));
    assert_eq!(failed["baseline_pending"], false);
    let evidence = recorded(&f, &failed)?;
    assert_eq!(
        evidence,
        json!({"capture_diagnostic":{
            "version":1,"stage":"usage ingestion","reason":"source_changed"
        }})
    );
    assert_eq!(f.revision(), revision);
    assert_eq!(offsets(), before);
    assert_eq!(f.totals(), [100, 100]);

    let retry = attempt(&f, "scheduled", |_| Ok(()))?;
    assert_eq!(retry["outcome"], "success");
    assert_eq!(retry["stats"]["files_appended"], 2);
    assert!(retry["stats"].get("baseline_pending").is_none());
    let saved = recorded(&f, &retry)?;
    assert_eq!(saved["baseline_pending"], false);
    assert_eq!(
        saved["capture_diagnostic"],
        json!({
            "version":1,"previous_failed_run_id":failed["run_id"]
        })
    );
    assert_eq!(f.totals(), [100; 5]);
    assert_eq!(f.revision(), revision + 1);

    let repeat = attempt(&f, "manual", |_| Ok(()))?;
    assert_eq!(repeat["stats"]["source_bytes_read"], 0);
    assert!(recorded(&f, &repeat)?.get("capture_diagnostic").is_none());
    assert_eq!(f.totals(), [100; 5]);
    assert_eq!(f.revision(), revision + 1);
    Ok(())
}

#[test]
fn adjacent_failures_keep_distinct_reasons_without_copying_legacy_evidence() -> Result<()> {
    let f = setup();
    append(&f.file("canary.jsonl"), &[meta("canary"), token(100, 1)]);
    let old = f.open();
    old.execute(
        "insert into capture_runs(request_kind,started_at,completed_at,outcome,ledger_revision,stats_json,error)
         values('scheduled','start','end','failed',0,?1,?1)",
        [PRIVATE],
    )?;
    let legacy_id = old.last_insert_rowid();
    drop(old);

    let busy = attempt(&f, "startup", |db| {
        db.busy_timeout(std::time::Duration::ZERO)?;
        let other = f.open();
        other.execute_batch("begin immediate")?;
        Ok(other)
    })?;
    assert_eq!(busy["outcome"], "failed");
    assert_eq!(busy["error"], FAILED);
    assert_eq!(
        recorded(&f, &busy)?,
        json!({"capture_diagnostic":{
            "version":1,"stage":"usage ingestion","reason":"sqlite_busy",
            "previous_failed_run_id":legacy_id
        }})
    );

    let abort = attempt(&f, "scheduled", |db| {
        db.execute_batch(
            "create temp trigger abort_write before insert on ledger_usage_events
             begin select raise(abort,'source changed during capture /private/canary'); end",
        )?;
        Ok(())
    })?;
    assert_eq!(abort["outcome"], "failed");
    assert_eq!(abort["error"], FAILED);
    assert_eq!(
        recorded(&f, &abort)?,
        json!({"capture_diagnostic":{
            "version":1,"stage":"usage ingestion","reason":"sqlite_constraint",
            "previous_failed_run_id":busy["run_id"]
        }})
    );
    assert!(f.totals().is_empty());

    let retry = attempt(&f, "manual", |_| Ok(()))?;
    assert_eq!(retry["outcome"], "success");
    assert_eq!(
        recorded(&f, &retry)?["capture_diagnostic"],
        json!({
            "version":1,"previous_failed_run_id":abort["run_id"]
        })
    );
    assert_eq!(f.totals(), [100]);
    assert_eq!(
        f.scalar::<String>("select stats_json from capture_runs order by run_id limit 1"),
        PRIVATE
    );
    Ok(())
}

#[test]
fn failed_audit_keeps_committed_stats_but_cannot_schedule_a_baseline() -> Result<()> {
    let f = setup();
    for key in ["a", "b"] {
        append(
            &f.file(&format!("{key}.jsonl")),
            &[meta(key), token(100, 1)],
        );
    }
    let _refresh = usage_ledger::try_lock_refresh(&f.path)?;
    let mut run = Capture::begin(&f.path, "manual")?;
    let limits = usage_ingest::CaptureLimits {
        batch_bytes: f.file("a.jsonl").metadata()?.len(),
        ..Default::default()
    };
    run.stats = usage_ingest::capture_with_limits(&mut f.open(), &f.home, false, limits, &[])?;
    assert_eq!(run.stats["baseline_pending"], true);
    assert_eq!(f.totals(), [100]);
    run.step = "capture audit";
    let result = write_audit(
        &mut Audit::default(),
        &f.root.path().join("missing-canary/audit.json"),
        run.run_id,
        &run.stats,
    );
    let reply = run.finish(&f.path, result, Instant::now())?;
    assert_eq!(reply["outcome"], "failed");
    assert_eq!(reply["error"], "Native capture failed during capture audit");
    assert_eq!(reply["baseline_pending"], false);
    assert!(!reply.to_string().contains("canary"));
    let mut stats = recorded(&f, &reply)?;
    assert_eq!(stats["baseline_pending"], true);
    assert_eq!(
        stats["capture_diagnostic"],
        json!({
            "version":1,"stage":"capture audit","reason":"io_not_found"
        })
    );
    let fields = stats.as_object_mut().unwrap();
    fields.remove("capture_diagnostic");
    fields.remove("baseline_pending");
    assert_eq!(stats, reply["stats"]);
    assert_eq!(f.totals(), [100]);
    Ok(())
}

#[test]
fn stale_completion_cannot_overwrite_or_link_through_an_interrupted_run() -> Result<()> {
    let f = setup();
    {
        let _refresh = usage_ledger::try_lock_refresh(&f.path)?;
        let first = Capture::begin(&f.path, "manual")?;
        let failed = first.finish(&f.path, Err(anyhow!(PRIVATE)), Instant::now())?;
        assert_eq!(
            recorded(&f, &failed)?,
            json!({"capture_diagnostic":{
                "version":1,"stage":"capture","reason":"other"
            }})
        );
        let stale = Capture::begin(&f.path, "scheduled")?;
        f.open().execute(
            "update capture_runs set outcome='interrupted',completed_at=started_at where run_id=?",
            [stale.run_id],
        )?;
        assert!(
            stale
                .finish(&f.path, Err(anyhow!(PRIVATE)), Instant::now())
                .is_err()
        );
        assert_eq!(
            f.scalar::<String>("select stats_json from capture_runs where outcome='interrupted'"),
            "{}"
        );
    }
    let startup = attempt(&f, "startup", |_| Ok(()))?;
    assert_eq!(startup["outcome"], "success");
    assert!(recorded(&f, &startup)?.get("capture_diagnostic").is_none());
    Ok(())
}

#[test]
fn only_typed_causes_select_a_reason() {
    let reason = |error: anyhow::Error| diagnostics::reason(&error.context(PRIVATE));
    assert_eq!(reason(anyhow!("source changed during capture")), "other");
    assert_eq!(reason(anyhow!("database is locked")), "other");
    assert_eq!(
        reason(anyhow!(usage_ingest::SourceChanged)),
        "source_changed"
    );
    assert_eq!(reason(io::Error::other(PRIVATE).into()), "io");
    assert_eq!(
        reason(io::Error::new(io::ErrorKind::NotFound, PRIVATE).into()),
        "io_not_found"
    );
    assert_eq!(
        reason(io::Error::new(io::ErrorKind::PermissionDenied, PRIVATE).into()),
        "io_permission_denied"
    );
    let malformed = serde_json::from_str::<Value>(PRIVATE).unwrap_err();
    assert_eq!(reason(malformed.into()), "json");
    for (code, expected) in [
        (ffi::SQLITE_BUSY_SNAPSHOT, "sqlite_busy"),
        (ffi::SQLITE_LOCKED_SHAREDCACHE, "sqlite_locked"),
        (ffi::SQLITE_IOERR_READ, "sqlite_io"),
        (ffi::SQLITE_FULL, "sqlite_full"),
        (ffi::SQLITE_CORRUPT, "sqlite_corrupt"),
        (ffi::SQLITE_ERROR, "database"),
    ] {
        let sql = rusqlite::Error::SqliteFailure(ffi::Error::new(code), Some(PRIVATE.into()));
        assert_eq!(reason(sql.into()), expected);
    }
}
