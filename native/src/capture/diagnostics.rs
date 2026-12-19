//! Private capture evidence. Never copy error messages or previous stats into a new run.
use anyhow::{Error, Result};
use rusqlite::{ErrorCode, OptionalExtension, Transaction};
use serde_json::{Value, json};
use std::io;

pub(super) fn reason(error: &Error) -> &'static str {
    for cause in error.chain() {
        if cause.is::<usage_ingest::SourceChanged>() {
            return "source_changed";
        }
        if let Some(sql) = cause.downcast_ref::<rusqlite::Error>() {
            return match sql.sqlite_error_code() {
                Some(ErrorCode::DatabaseBusy) => "sqlite_busy",
                Some(ErrorCode::DatabaseLocked) => "sqlite_locked",
                Some(ErrorCode::SystemIoFailure) => "sqlite_io",
                Some(ErrorCode::DiskFull) => "sqlite_full",
                Some(ErrorCode::ConstraintViolation) => "sqlite_constraint",
                Some(ErrorCode::DatabaseCorrupt) => "sqlite_corrupt",
                _ => "database",
            };
        }
        if let Some(e) = cause.downcast_ref::<io::Error>() {
            return match e.kind() {
                io::ErrorKind::NotFound => "io_not_found",
                io::ErrorKind::PermissionDenied => "io_permission_denied",
                _ => "io",
            };
        }
        if let Some(e) = cause.downcast_ref::<serde_json::Error>() {
            return if e.is_io() { "io" } else { "json" };
        }
    }
    "other"
}

pub(super) fn stored_stats(
    tx: &Transaction<'_>,
    run_id: i64,
    stats: &Value,
    stage: &'static str,
    failure: Option<&Error>,
) -> Result<String> {
    // Link only adjacent attempts, including consecutive failures across restarts.
    // A success after a failure need not be automatic or imply full coverage.
    let previous: Option<i64> = tx
        .query_row(
            "select case when outcome='failed' and completed_at is not null then run_id end
             from capture_runs where run_id < ? order by run_id desc limit 1",
            [run_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    if failure.is_none() && previous.is_none() {
        return Ok(stats.to_string());
    }
    let mut evidence = json!({"version": 1});
    if let Some(error) = failure {
        evidence["stage"] = json!(stage);
        evidence["reason"] = json!(reason(error));
    }
    if let Some(id) = previous {
        evidence["previous_failed_run_id"] = json!(id);
    }
    let mut stored = stats.clone();
    stored["capture_diagnostic"] = evidence;
    Ok(stored.to_string())
}
