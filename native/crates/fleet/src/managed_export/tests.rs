use super::{saved, storage};
use anyhow::{Context, Result};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};
use usage_ledger::{CollectorLock, ROLLOUT_RECEIPT};

struct Synthetic {
    _temp: tempfile::TempDir,
    root: PathBuf,
    dir: PathBuf,
    path: PathBuf,
}

impl Synthetic {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let root = usage_profile::canonical(temp.path())?.join("account %23 ?#");
        #[cfg(windows)]
        let root = root.with_file_name("test account %23 #");
        let dir = root.join(".codex/.codex-usage");
        fs::create_dir_all(&dir)?;
        let path = dir.join("usage-ledger.sqlite3");
        Ok(Self {
            _temp: temp,
            root,
            dir,
            path,
        })
    }

    fn start(&self, managed: bool) -> Result<(Connection, CollectorLock)> {
        let lock = CollectorLock::try_acquire(&self.dir)?.context("busy test ledger")?;
        let (db, _refresh) = if managed {
            lock.startup_managed()?
        } else {
            lock.startup()?
        };
        Ok((db, lock))
    }

    fn seed(&self, managed: bool) -> Result<()> {
        let (mut db, _lock) = self.start(managed)?;
        let tx = db.transaction()?;
        usage_ledger::audio::install(&tx)?;
        tx.execute_batch(
            r#"
            insert into ledger_meta values ('audio_coverage_v1','{"status":"complete"}');
            insert into ledger_projects values (1,'SECRET','/SECRET/example','["SECRET"]','');
            insert into capture_runs (request_kind,started_at,completed_at,outcome,ledger_revision,stats_json,error)
            values ('test','2026-12-01','2026-12-01','success',1,'{}','SECRET');
            "#,
        )?;
        usage_ledger::advance(&tx)?;
        tx.commit()?;
        Ok(())
    }

    fn packet(&self) -> Result<Vec<u8>> {
        saved::encode(storage::read(&self.root)?)
    }

    fn refuse(&self) {
        assert!(self.packet().is_err(), "accepted an invalid ledger");
    }
}

fn decode(packet: &[u8]) -> Result<Value> {
    let mut bytes = String::new();
    flate2::read::GzDecoder::new(packet).read_to_string(&mut bytes)?;
    assert!(bytes.is_ascii() && !bytes.contains("SECRET"));
    Ok(serde_json::from_str(&bytes)?)
}

fn listing(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for item in fs::read_dir(dir)? {
        files.push(item?.path());
    }
    files.sort();
    Ok(files)
}

#[test]
fn idle_original_exports_without_sources_or_sidecar_creation() -> Result<()> {
    let s = Synthetic::new()?;
    s.refuse();
    assert!(listing(&s.dir)?.is_empty());
    s.seed(true)?;
    let before = listing(&s.dir)?;
    let db = fs::read(&s.path)?;
    let receipt = fs::read(s.dir.join(ROLLOUT_RECEIPT))?;
    let packet = s.packet()?;
    assert_eq!(packet, s.packet()?);
    let data = decode(&packet)?;
    assert_eq!(data["capture"], json!(["2026-12-01", "success"]));
    assert_eq!(data["revision"], 1);
    assert_eq!(data["tables"]["project"][0][2], "example");
    assert_eq!(data["audio"], json!({"status":"complete","events":[]}));
    assert_eq!(listing(&s.dir)?, before);
    assert_eq!(fs::read(&s.path)?, db);
    assert_eq!(fs::read(s.dir.join(ROLLOUT_RECEIPT))?, receipt);
    Ok(())
}

#[test]
fn wal_uses_only_the_latest_committed_completed_capture() -> Result<()> {
    let s = Synthetic::new()?;
    let (mut db, _lock) = s.start(true)?;
    s.refuse();
    db.execute_batch(
        "insert into capture_runs (request_kind,started_at,completed_at,outcome,ledger_revision,stats_json,error)
         values ('test','2026-12-01','2026-12-01','success',0,'{}','SECRET')"
    )?;
    let before = s.packet()?;
    let tx = db.transaction()?;
    tx.execute("update capture_runs set outcome='failed'", [])?;
    assert_eq!(before, s.packet()?);
    tx.commit()?;
    s.refuse();
    Ok(())
}

#[test]
fn a_partial_commit_never_borrows_an_earlier_success() -> Result<()> {
    let s = Synthetic::new()?;
    s.seed(true)?;
    let (mut db, _lock) = s.start(true)?;
    db.execute_batch(
        "insert into capture_runs (request_kind,started_at,outcome,ledger_revision,stats_json,error)
         values ('scheduled','2026-12-02','running',1,'{}','')",
    )?;
    s.refuse();
    let tx = db.transaction()?;
    usage_ledger::advance(&tx)?;
    tx.commit()?;
    s.refuse();
    let mut attempts = 0;
    let packet = usage_ledger::read_after_capture(|| {
        attempts += 1;
        if attempts == 2 {
            db.execute_batch(
                "update capture_runs set completed_at='2026-12-03',outcome='success',
                 ledger_revision=2 where outcome='running'",
            )?;
        }
        s.packet()
    })?;
    assert_eq!(attempts, 2);
    let data = decode(&packet)?;
    assert_eq!(data["revision"], 2);
    assert_eq!(data["capture"], json!(["2026-12-03", "success"]));
    db.execute_batch("update capture_runs set outcome='failed' where ledger_revision=2")?;
    let mut attempts = 0;
    assert!(
        usage_ledger::read_after_capture(|| {
            attempts += 1;
            s.packet()
        })
        .is_err()
    );
    assert_eq!(attempts, 1);
    Ok(())
}

#[test]
fn a_stale_shared_index_must_not_be_repaired_or_hide_wal_commits() -> Result<()> {
    let s = Synthetic::new()?;
    s.seed(true)?;
    let (db, lock) = s.start(true)?;
    db.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )?;
    let tx = db.unchecked_transaction()?;
    let revision = usage_ledger::advance(&tx)?;
    tx.commit()?;
    drop((db, lock));
    let wal = s.dir.join("usage-ledger.sqlite3-wal");
    let shm = s.dir.join("usage-ledger.sqlite3-shm");
    let before = (fs::read(&s.path)?, fs::read(&wal)?);
    assert!(!before.1.is_empty());
    let stale = vec![0; 32768];
    fs::write(&shm, &stale)?;
    if let Ok(packet) = s.packet() {
        assert_eq!(decode(&packet)?["revision"], revision);
    }
    assert!(fs::read(&shm)? == stale, "export repaired a stale SHM");
    assert!(fs::read(&s.path)? == before.0);
    assert!(fs::read(&wal)? == before.1);
    Ok(())
}

#[test]
fn migration_requires_the_original_sealed_receipt() -> Result<()> {
    let s = Synthetic::new()?;
    s.seed(false)?;
    s.refuse();
    drop(s.start(true)?);
    assert_eq!(decode(&s.packet()?)?["revision"], 1);
    let seal = listing(&s.dir)?
        .into_iter()
        .map(|p| p.join("snapshot.json"))
        .find(|p| p.is_file())
        .context("no migration receipt")?;
    fs::write(&seal, b"{}")?;
    s.refuse();
    assert_eq!(fs::read(seal)?, b"{}");
    Ok(())
}

#[test]
fn absent_wrong_or_detached_receipt_never_grants_access() -> Result<()> {
    let s = Synthetic::new()?;
    s.seed(true)?;
    let receipt = s.dir.join(ROLLOUT_RECEIPT);
    let original = fs::read(&receipt)?;
    fs::write(&receipt, b"{}")?;
    s.refuse();
    fs::write(&receipt, &original)?;
    s.packet()?;
    let renamed = s.dir.join("moved");
    fs::rename(&s.path, &renamed)?;
    fs::copy(&renamed, &s.path)?;
    s.refuse();
    fs::remove_file(&s.path)?;
    fs::rename(&renamed, &s.path)?;
    fs::remove_file(&receipt)?;
    s.refuse();
    assert!(!receipt.try_exists()?);
    Ok(())
}

#[test]
fn pending_damaged_guards_audio_and_relayed_evidence_are_refused() -> Result<()> {
    for damage in [
        "update ledger_meta set key='native_v3_pending' where key='native_v3_adopted'",
        "drop trigger usage_native_v3_capture_runs_update",
        "drop trigger codex_writer_ledger_meta_update",
        "create trigger foreign_hook before update on ledger_meta begin select 1; end",
        "delete from ledger_meta where key='native_audio_contract_v1'",
        "insert into ledger_sources values
         (10,'fleet:other:1','SECRET','','active','','',1,0,'2026-12-01',null,0,0,'','')",
    ] {
        let s = Synthetic::new()?;
        s.seed(true)?;
        let (db, _lock) = s.start(true)?;
        s.packet()?;
        db.execute_batch(damage)?;
        s.refuse();
    }
    Ok(())
}

#[test]
fn explicit_markers_and_linked_or_orphaned_files_are_refused() -> Result<()> {
    let s = Synthetic::new()?;
    s.seed(true)?;
    for dir in [&s.root, &s.root.join(".codex"), &s.dir] {
        for name in [".codex-usage-sandbox", ".codex-usage-profile"] {
            let marker = dir.join(name);
            fs::write(&marker, b"")?;
            s.refuse();
            fs::remove_file(marker)?;
        }
    }
    for path in [&s.path, &s.dir.join(ROLLOUT_RECEIPT)] {
        let extra = s.dir.join("alias");
        fs::hard_link(path, &extra)?;
        s.refuse();
        fs::remove_file(extra)?;
    }
    for suffix in ["wal", "shm", "journal"] {
        let extra = s.dir.join(format!("usage-ledger.sqlite3-{suffix}"));
        fs::copy(&s.path, &extra)?;
        let before = listing(&s.dir)?;
        s.refuse();
        assert_eq!(listing(&s.dir)?, before);
        fs::remove_file(extra)?;
    }
    s.packet()?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn aliases_and_shared_permissions_do_not_get_repaired() -> Result<()> {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let s = Synthetic::new()?;
    s.seed(true)?;
    let receipt = s.dir.join(ROLLOUT_RECEIPT);
    for path in [&s.path, &receipt, &s.dir, &s.root.join(".codex")] {
        let moved = path.with_file_name("redirected");
        fs::rename(path, &moved)?;
        symlink(&moved, path)?;
        s.refuse();
        fs::remove_file(path)?;
        fs::rename(moved, path)?;
        let perms = path.metadata()?.permissions();
        fs::set_permissions(path, fs::Permissions::from_mode(0o777))?;
        s.refuse();
        assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o777);
        fs::set_permissions(path, perms)?;
    }
    for suffix in ["wal", "shm", "journal"] {
        let alias = s.dir.join(format!("usage-ledger.sqlite3-{suffix}"));
        symlink(&s.path, &alias)?;
        s.refuse();
        fs::remove_file(alias)?;
    }
    // An unrelated invalid sessions entry is not a managed export input.
    symlink(s.root.join("absent"), s.root.join(".codex/sessions"))?;
    s.packet()?;
    Ok(())
}

#[cfg(unix)]
#[allow(dead_code)]
mod common {
    use crate as usage_fleet;
    include!("../../tests/common/mod.rs");
}

#[cfg(unix)]
#[test]
fn populated_packet_matches_private_3_1_4_json() -> Result<()> {
    use sha2::{Digest, Sha256};
    let s = Synthetic::new()?;
    assert_eq!(common::fixture(&s.root, ".codex")?, s.path);
    let (mut db, lock) = s.start(true)?;
    let tx = db.transaction()?;
    // The standalone parity fixture has an unfinished capture. Only its
    // completed data can be exported through the managed entry point.
    tx.execute("delete from capture_runs where completed_at is null", [])?;
    usage_ledger::audio::install(&tx)?;
    tx.execute_batch(
        r#"insert into ledger_meta values ('audio_coverage_v1','{"status":"partial"}')"#,
    )?;
    tx.execute(
        "insert into ledger_audio_events values (100,?1,?2,?3,123,34,'generate','succeeded',100,0,42,1)",
        ["a".repeat(64), "b".repeat(64), "c".repeat(64)],
    )?;
    tx.commit()?;
    let live = s.packet()?;
    drop((db, lock));
    let idle = s.packet()?;
    assert_eq!(idle, live);
    let data = decode(&idle)?;
    assert_eq!(data["tables"]["usage"].as_array().unwrap().len(), 2);
    assert_eq!(data["audio"]["events"][0][10], 42);
    // Exact stdout after gzip decompression, generated independently with
    // rc-77d46035's fleet_export.py on this synthetic fixture with the WAL open.
    let mut raw = Vec::new();
    flate2::read::GzDecoder::new(&idle[..]).read_to_end(&mut raw)?;
    assert_eq!(
        hex::encode(Sha256::digest(raw)),
        "1d525e27e466a93043f57608b4ba9bac27d442d0e811c1724c5b73b2da26aebd"
    );
    Ok(())
}
