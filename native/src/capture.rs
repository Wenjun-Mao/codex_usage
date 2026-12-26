//! One scheduled or manual capture. Hold parser ownership across the operation,
//! but never hold SQLite locks during an app-server RPC or audit file write.
mod diagnostics;
#[cfg(test)]
mod tests;

use crate::profile::Profile;
use anyhow::{Context, Result, ensure};
use chrono::Utc;
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};
use usage_agent::Request;

#[derive(Default)]
pub(crate) struct Writer {
    audit: Audit,
    archive: usage_ingest::ArchiveRecovery,
    images: Option<String>,
    audio: Option<String>,
}

impl Writer {
    pub fn resume_images(&mut self, home: &Path, profile: &Profile) -> Result<bool> {
        Self::resume(&mut self.images, home, profile, |db| {
            usage_signals::resume_images(db, home)
        })
    }

    pub fn resume_audio(
        &mut self,
        home: &Path,
        profile: &Profile,
        budget: u64,
        should_yield: &dyn Fn() -> bool,
    ) -> Result<bool> {
        Self::resume(&mut self.audio, home, profile, |db| {
            if should_yield() {
                return Ok(false);
            }
            usage_ingest::resume_audio(db, home, budget, should_yield)
        })
    }

    fn resume(
        pending: &mut Option<String>,
        home: &Path,
        profile: &Profile,
        pass: impl FnOnce(&mut Connection) -> Result<bool>,
    ) -> Result<bool> {
        let Some(identity) = pending.take() else {
            return Ok(false);
        };
        profile.check_home(home)?;
        let path = home.join(".codex-usage/usage-ledger.sqlite3");
        let _refresh = usage_ledger::try_lock_refresh(&path)?;
        profile.check_home(home)?;
        ensure!(
            usage_ledger::file_identity(&usage_ledger::open_reader(&path)?)? == identity,
            "capture ledger replaced"
        );
        let mut db = usage_ledger::open_writer(&path)?;
        ensure!(
            usage_ledger::file_identity(&db)? == identity,
            "capture ledger replaced"
        );
        profile.check_home(home)?;
        if pass(&mut db)? {
            *pending = Some(identity);
        }
        Ok(pending.is_some())
    }
}

/// The CLI grants one new file. Later manual captures may replace only
/// this collector's own immediately preceding audit, never arbitrary data.
#[derive(Default)]
pub(crate) struct Audit {
    last: Option<(PathBuf, Vec<u8>)>,
}

struct Capture<'a> {
    run_id: i64,
    kind: &'a str,
    stats: Value,
    speed: Value,
    step: &'static str,
    more: bool,
    identity: String,
}

impl<'a> Capture<'a> {
    fn begin(path: &Path, kind: &'a str) -> Result<Self> {
        let db = usage_ledger::open_writer(path)?;
        let tx = db.unchecked_transaction()?;
        let identity = usage_ledger::file_identity(&tx)?;
        tx.execute("insert into capture_runs(request_kind,started_at,outcome,ledger_revision,stats_json,error)
            values(?,?,'running',?,'{}','')",params![kind,Utc::now().to_rfc3339(),usage_ledger::revision(&tx)?])?;
        let run_id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(Self {
            run_id,
            kind,
            stats: json!({}),
            speed: Value::Null,
            step: "capture",
            more: false,
            identity,
        })
    }

    fn db(&self, path: &Path) -> Result<Connection> {
        let db = usage_ledger::open_writer(path)?;
        ensure!(
            self.identity == usage_ledger::file_identity(&db)?,
            "capture ledger replaced"
        );
        Ok(db)
    }

    fn execute(
        &mut self,
        path: &Path,
        r: &Request,
        guard: &Profile,
        writer: &mut Writer,
    ) -> Result<()> {
        self.step = "quota probe";
        let probe = guard.probe(&r.home)?;
        guard.check_home(&r.home)?;
        let mut db = self.db(path)?;
        probe.publish(&mut db, self.run_id)?;
        self.step = "session inventory";
        ensure!(
            ["sessions", "archived_sessions"]
                .iter()
                .any(|p| r.home.join(p).is_dir()),
            "no session folders"
        );
        let preferred: Vec<String> = serde_json::from_value(r.body["preferred_paths"].clone())?;
        let auto = r.settings["auto_project_transitions"]
            .as_bool()
            .unwrap_or(true);
        self.step = "usage ingestion";
        let project_root = guard.project_root(&r.home)?;
        self.stats = usage_ingest::capture_scoped(
            &mut db,
            &r.home,
            &project_root,
            auto,
            Default::default(),
            &preferred,
        )?;
        // A rejected archive does not invalidate the committed live capture.
        // No additional quota probes, watcher events or baseline flights.
        match writer.archive.advance(&mut db, &r.home, &project_root) {
            Ok(Some(n)) => {
                self.stats["rebuilt_files"] =
                    json!(self.stats["rebuilt_files"].as_u64().unwrap_or(0) + 1);
                self.stats["archive_recovery"] = json!({"added":n});
            }
            Ok(None) if writer.archive.pending() => {
                self.stats["archive_recovery"] = json!("pending")
            }
            Err(_) => self.stats["archive_recovery"] = json!("unverified"),
            Ok(None) => {}
        }
        if let Some(name) = r.body["audit_path"].as_str() {
            self.step = "capture audit";
            let audit = Path::new(name);
            guard.audit(audit, &r.home)?;
            ensure!(
                !audit.starts_with(&r.home),
                "capture audit must be separate from home"
            );
            write_audit(&mut writer.audit, audit, self.run_id, &self.stats)?;
        }
        self.step = "image and speed recovery";
        let (speed, pending_images) = usage_signals::recover_with_backlog(&mut db, &r.home)?;
        self.speed = speed;
        self.step = "historical quota";
        usage_probe::recover(&mut db, &r.home)?;
        writer.images = pending_images.then(|| self.identity.clone());
        // This is only an idle scheduling hint. Failure to establish it must
        // not invalidate the foreground capture or start speculative work.
        writer.audio = usage_ingest::audio_pending(&db)
            .unwrap_or(false)
            .then(|| self.identity.clone());
        self.more = self.stats["baseline_pending"].as_bool().unwrap_or(false);
        Ok(())
    }

    fn finish(mut self, path: &Path, result: Result<()>, started: Instant) -> Result<Value> {
        let mut db = self.db(path)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ok = result.is_ok();
        let stats_json = diagnostics::stored_stats(
            &tx,
            self.run_id,
            &self.stats,
            self.step,
            result.as_ref().err(),
        )?;
        let outcome = if ok { "success" } else { "failed" };
        let error = if ok {
            String::new()
        } else {
            format!("Native capture failed during {}", self.step)
        };
        let read = |key: &str| self.stats[key].as_i64().unwrap_or(0);
        let n = tx.execute(
            "update capture_runs set completed_at=?,outcome=?,ledger_revision=?,files_total=?,
            files_parsed=?,pending_files=?,pending_bytes=?,source_bytes_read=?,stats_json=?,error=?
            where run_id=? and outcome='running'",
            params![
                Utc::now().to_rfc3339(),
                outcome,
                usage_ledger::revision(&tx)?,
                read("files_total"),
                read("files_parsed"),
                read("pending_files"),
                read("pending_bytes"),
                read("source_bytes_read"),
                stats_json,
                error,
                self.run_id
            ],
        )?;
        ensure!(n == 1, "capture no longer active");
        tx.commit()?;
        let tx = db.transaction()?;
        let status = usage_dashboard::status(&tx, Utc::now())?;
        tx.commit()?;
        let _ = usage_ledger::checkpoint(&db);
        if let Some(stats) = self.stats.as_object_mut() {
            stats.remove("baseline_pending");
        }
        Ok(
            json!({"run_id":self.run_id,"request_kind":self.kind,"outcome":outcome,
            "elapsed_seconds":started.elapsed().as_secs_f64(),"status":status,
            "stats":self.stats,"error":error,"speed_recovery":self.speed,"baseline_pending":ok&&self.more}),
        )
    }
}

pub fn run(path: &Path, r: &Request, guard: &Profile, writer: &mut Writer) -> Result<Value> {
    writer.images = None;
    writer.audio = None;
    let started = Instant::now();
    let _refresh = usage_ledger::try_lock_refresh(path)?;
    let kind = r.body["request_kind"]
        .as_str()
        .context("capture kind required")?;
    let mut c = Capture::begin(path, kind)?;
    let result = c.execute(path, r, guard, writer);
    if let Err(error) = &result
        && !guard.managed()
        && std::env::var_os("CODEX_USAGE_TEST_TRACE").is_some()
    {
        let reason = diagnostics::reason(error);
        eprintln!("capture failed at {}: {reason}", c.step);
    }
    // A failed probe or ingestion can coincide with a home replacement.
    // Leave the original run for interrupted-run recovery in that case.
    guard.check_home(&r.home)?;
    let mut reply = c.finish(path, result, started)?;
    if writer.images.is_some() {
        reply["image_backlog"] = json!(true);
    }
    if writer.audio.is_some() {
        reply["audio_backlog"] = json!(true);
    }
    Ok(reply)
}

fn write_audit(output: &mut Audit, path: &Path, run: i64, stats: &Value) -> Result<()> {
    let dir = path.parent().context("missing audit directory")?;
    let mut f = tempfile::NamedTempFile::new_in(dir)?;
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        s => s,
    };
    let machine = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        s => s,
    };
    // The parser is in-process. Never synthesize Python process-pool evidence.
    let payload = json!({"version":1,"capture_run_id":run,"parent_pid":std::process::id(),
        "sys_platform":platform,"machine":machine,"engine":"native-rust",
        "usage_run":{"resolved_worker_count":1,"worker_pids":[],"max_concurrency":1,
        "used_serial_fallback":false,"infrastructure_error":"","span_count":0,
        "file_error_count":stats["file_errors"]}});
    let mut bytes = serde_json::to_vec(&payload)?;
    bytes.push(b'\n');
    #[cfg(windows)]
    usage_profile::windows::secure(f.as_file(), false)?;
    f.write_all(&bytes)?;
    f.as_file_mut().sync_all()?;
    if let Some((previous, expected)) = &output.last {
        ensure!(previous == path, "audit output changed");
        let mut current = Vec::new();
        File::open(path)?
            .take(expected.len() as u64 + 1)
            .read_to_end(&mut current)?;
        ensure!(&current == expected, "audit was replaced");
        f.persist(path)?;
    } else {
        f.persist_noclobber(path)?;
    }
    output.last = Some((path.into(), bytes));
    Ok(())
}
