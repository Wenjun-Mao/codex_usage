//! Background-only physical WAL maintenance. Never create or migrate a DB,
//! wait for a parser/writer/reader, or retain writer admission during PASSIVE.
use super::{
    CollectorLock, connect_with_policy, file_identity, maintenance, privacy, schema::Catalog,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, ErrorCode};
use serde::Serialize;
use std::{io::ErrorKind, path::Path, time::Instant};

const PRESSURE_RESERVE: u64 = 512 * 1024 * 1024;

#[derive(Debug, Default, Serialize)]
pub struct CheckpointResult {
    pub outcome: &'static str,
    pub mode: &'static str,
    pub busy: Option<i64>,
    pub log_frames: Option<i64>,
    pub checkpointed_frames: Option<i64>,
    pub wal_before: u64,
    pub wal_after: u64,
    pub main_growth_reservation: u64,
    pub free_bytes: Option<u64>,
    pub seconds: f64,
}

impl CheckpointResult {
    pub fn finished(&self) -> bool {
        matches!(
            self.outcome,
            "absent" | "not_wal" | "complete" | "reclaimed"
        )
    }

    fn progress(&mut self, db: &Connection, mode: &'static str) -> Result<bool> {
        self.mode = mode;
        let (busy, frames, copied): (i64, i64, i64) =
            db.query_row(&format!("pragma main.wal_checkpoint({mode})"), [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
        self.busy = Some(busy);
        self.log_frames = Some(frames);
        self.checkpointed_frames = Some(copied);
        self.outcome = if busy != 0 {
            "busy"
        } else if frames < 0 || frames != copied {
            "partial"
        } else {
            "complete"
        };
        Ok(self.outcome == "complete")
    }
}

fn size(wal: &Path) -> Result<u64> {
    match wal.symlink_metadata() {
        Ok(meta) => {
            ensure!(meta.is_file(), "invalid WAL");
            Ok(meta.len())
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(0),
        Err(e) => Err(e.into()),
    }
}

impl CollectorLock {
    fn check_handle(&self, db: &Connection) -> Result<()> {
        self.verify()?;
        ensure!(
            self.identity.get() == Some(&file_identity(db)?),
            "collector ledger replaced"
        );
        Ok(())
    }

    /// A retryable outcome is not consent to wait. The scheduler must
    /// recheck generation and idle state before requesting another attempt.
    pub fn checkpoint(&self, reclaim: bool) -> Result<CheckpointResult> {
        let started = Instant::now();
        self.verify()?;
        ensure!(self.identity.get().is_some(), "collector not started");
        let path = &self.path;
        ensure!(
            privacy::canonical(path, false)? == *path,
            "collector path changed"
        );
        let wal = privacy::sidecar(path, "-wal");
        let mut result = CheckpointResult {
            outcome: "deferred",
            mode: "PASSIVE",
            wal_before: size(&wal)?,
            ..Default::default()
        };
        if result.wal_before == 0 {
            result.outcome = "absent";
        } else {
            let attempt = self.attempt(&mut result, reclaim);
            match attempt {
                Err(e)
                    if matches!(
                        e.downcast_ref::<rusqlite::Error>()
                            .and_then(|sql| sql.sqlite_error_code()),
                        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
                    ) =>
                {
                    result.outcome = "busy"
                }
                other => other?,
            }
        }
        result.wal_after = size(&wal)?;
        if matches!(result.outcome, "absent" | "reclaimed") && result.wal_after > 0 {
            result.outcome = "reclaim_deferred";
        }
        result.seconds = started.elapsed().as_secs_f64();
        Ok(result)
    }

    fn attempt(&self, result: &mut CheckpointResult, reclaim: bool) -> Result<()> {
        let path = &self.path;
        let Some(physical) = maintenance::physical_lock(path)? else {
            result.outcome = "busy";
            return Ok(());
        };
        let db = {
            let Some(_permit) = self.activity.try_idle() else {
                return Ok(());
            };
            let db = connect_with_policy(path, true, true)?;
            self.check_handle(&db)?;
            ensure!(
                privacy::check_files(path, true)?,
                "collector ledger missing"
            );
            db
        };
        let tx = db.unchecked_transaction()?;
        Catalog::read(&tx)?.validate(&tx)?;
        let mode: String = tx.query_row("pragma main.journal_mode", [], |r| r.get(0))?;
        if mode != "wal" {
            result.outcome = "not_wal";
            return Ok(());
        }
        let (growth, free, fits) = maintenance::reservation(&tx, path)?;
        tx.commit()?;
        result.free_bytes = Some(free);
        result.main_growth_reservation = growth;
        if !fits {
            result.outcome = "storage_pressure";
            return Ok(());
        }
        self.check_handle(&db)?;
        maintenance::verify_physical(path, &physical)?;
        if !result.progress(&db, "PASSIVE")? {
            return Ok(());
        }
        // An ordinary append should keep the allocation for reuse. Only an
        // explicit startup/rebuild event or disk pressure justifies TRUNCATE.
        if !reclaim && free >= PRESSURE_RESERVE {
            return Ok(());
        }

        self.truncate(db, &physical, result)
    }

    fn truncate(
        &self,
        db: Connection,
        physical: &maintenance::FileLease,
        result: &mut CheckpointResult,
    ) -> Result<()> {
        let path = &self.path;
        result.outcome = "reclaim_deferred";
        let Ok(_start) = self.activity.parser_start().try_lock() else {
            return Ok(());
        };
        let Some(refresh) = maintenance::try_refresh(path)? else {
            return Ok(());
        };
        let Some(permit) = self.activity.try_idle() else {
            return Ok(());
        };
        // Also on errors, drop the exclusive connection before the guards.
        let exclusive = db;
        // Claim SQLite's cross-process fence before sampling NOOP. A writer
        // racing PASSIVE must be deferred, not copied under an exclusive lock.
        let mode: String =
            exclusive.query_row("pragma main.locking_mode=exclusive", [], |r| r.get(0))?;
        ensure!(mode == "exclusive", "exclusive checkpoint unavailable");
        exclusive.execute_batch("begin exclusive; commit;")?;
        self.check_handle(&exclusive)?;
        maintenance::verify_physical(path, physical)?;
        refresh.verify(path)?;
        if !result.progress(&exclusive, "NOOP")? || !permit.idle() {
            result.outcome = "reclaim_deferred";
        } else if result.progress(&exclusive, "TRUNCATE")? {
            result.outcome = "reclaimed";
        }
        exclusive
            .close()
            .map_err(|(_, e)| e)
            .context("checkpoint close failed")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_external_append_is_not_copied_under_exclusive_lock() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join(".codex-usage");
        std::fs::create_dir(&dir)?;
        let owner = CollectorLock::try_acquire(&dir)?.unwrap();
        let (writer, parser) = owner.startup()?;
        writer.execute_batch("create table external(value integer)")?;
        let db = connect_with_policy(&owner.path, true, true)?;
        drop((writer, parser));
        let physical = maintenance::physical_lock(&owner.path)?.unwrap();
        let mut result = CheckpointResult::default();
        assert!(result.progress(&db, "PASSIVE")?);
        Connection::open(&owner.path)?.execute_batch("insert into external values (1)")?;
        owner.truncate(db, &physical, &mut result)?;
        assert_eq!(result.mode, "NOOP");
        assert_eq!(result.outcome, "reclaim_deferred");
        assert!(result.log_frames > result.checkpointed_frames);
        drop(physical);
        assert_eq!(owner.checkpoint(true)?.outcome, "reclaimed");
        Ok(())
    }
}
