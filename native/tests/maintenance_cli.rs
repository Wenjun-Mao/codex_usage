//! Subprocess contract; the child never inherits host configuration.
use anyhow::Result;
use serde_json::Value;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use usage_ledger as ledger;

struct Profile {
    _temp: tempfile::TempDir,
    root: PathBuf,
    db: PathBuf,
}

impl Profile {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let root = usage_profile::canonical(temp.path())?;
        let marker = root.join(".codex-usage-sandbox");
        fs::write(&marker, b"codex-usage-test-v1\n")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
            fs::set_permissions(&marker, fs::Permissions::from_mode(0o600))?;
        }
        let db = root
            .join("home")
            .join(".codex-usage")
            .join("usage-ledger.sqlite3");
        Ok(Self {
            _temp: temp,
            root,
            db,
        })
    }

    fn seed(&self, legacy: bool) -> Result<()> {
        let db = ledger::open_writer(&self.db)?;
        db.execute_batch("
            insert into ledger_sources values(1,'s','path','dir','active','1','2',100,1,'date',null,0,0,'','');
            insert into ledger_generations values(1,1,'g',1,'trusted',100,1,'h','b',1,'a','b');
            insert into ledger_projects values(1,'project','test','[]','');
            insert into ledger_tasks values('task','','root','test',1,'','a','b');
            insert into ledger_contexts values(1,'context',1,'','','','','','[]');
            insert into ledger_models values(1,'model');
            insert into ledger_usage_events values(1,1,1,'date',42,'task','turn',1,1,'','root',3,1,1,4,2,7);
            update ledger_meta set value='17' where key='ledger_revision';")?;
        if legacy {
            db.execute_batch("pragma journal_mode=delete")?;
            let names = db.prepare(
                "select name from sqlite_schema where type='trigger' and name glob 'codex_writer_*'")?
                .query_map([], |r| r.get::<_,String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for name in names {
                db.execute(&format!("drop trigger {name}"), [])?;
            }
            db.execute_batch(
                "delete from ledger_meta where key='accounting_writer_epoch';
                update ledger_meta set value='6' where key='schema_version'",
            )?;
        }
        Ok(())
    }

    fn command(&self, action: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_codex-usage-maintain"));
        cmd.env_clear()
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .env("CODEX_USAGE_NATIVE_SANDBOX", &self.root)
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .env("CODEX_HOME", self.root.join("home"))
            .env("SQLITE_TMPDIR", &self.root)
            .arg(action);
        for key in ["TMPDIR", "TEMP", "TMP", "SystemRoot", "WINDIR"] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd
    }

    fn run(&self, action: &str) -> Command {
        let mut cmd = self.command(action);
        cmd.arg("--ledger").arg(&self.db);
        cmd
    }

    fn verify(&self, receipt: &Path) -> Command {
        let mut cmd = self.command("verify-snapshot");
        cmd.arg("--receipt").arg(receipt);
        cmd
    }

    fn snapshot(&self, destination: &Path) -> Command {
        let mut cmd = self.run("snapshot");
        cmd.arg("--destination").arg(destination);
        cmd
    }

    fn no_backups(&self) -> Result<()> {
        for entry in self.db.parent().unwrap().read_dir()? {
            assert!(!entry?.file_name().to_string_lossy().contains("backup"));
        }
        for entry in self.root.read_dir()? {
            assert!(
                !entry?
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".preflight-")
            );
        }
        Ok(())
    }
}

fn success(cmd: &mut Command) -> Result<Value> {
    let out = cmd.output()?;
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    Ok(serde_json::from_slice(&out.stdout)?)
}

fn refused(cmd: &mut Command) -> Result<Output> {
    let out = cmd.output()?;
    assert!(
        !out.status.success() && out.stdout.is_empty() && !out.stderr.is_empty(),
        "{out:?}"
    );
    Ok(out)
}

fn check_usage(path: &Path) -> Result<()> {
    let db = ledger::open_reader(path)?;
    assert_eq!(ledger::revision(&db)?, 17);
    let tokens: i64 = db.query_row("select total_tokens from ledger_usage_events", [], |r| {
        r.get(0)
    })?;
    assert_eq!(tokens, 7);
    Ok(())
}

#[test]
fn rehearsal_is_disposable_apply_is_reversible_and_repeat_is_noop() -> Result<()> {
    let p = Profile::new()?;
    p.seed(true)?;
    let original = fs::read(&p.db)?;
    let plan = success(&mut p.run("migrate"))?;
    assert_eq!(plan["mode"], "preflight");
    assert_eq!(plan["would_migrate"], true);
    assert_eq!(plan["from_schema"], 6);
    assert_eq!(plan["target_schema"], ledger::SCHEMA_VERSION);
    assert_eq!(original, fs::read(&p.db)?);
    p.no_backups()?;
    let result = success(p.run("migrate").arg("--apply"))?;
    assert_eq!(result["status"], "migrated");
    assert_eq!(result["ledger"]["schema_version"], ledger::SCHEMA_VERSION);
    assert_eq!(result["ledger"]["journal_mode"], "wal");
    check_usage(&p.db)?;
    drop(ledger::open_writer(&p.db)?);
    let receipt = Path::new(result["receipt"].as_str().unwrap());
    let verified = success(&mut p.verify(receipt))?;
    let backup = &verified["verified"];
    assert_eq!(backup["schema_version"], 6);
    assert_eq!(backup["source"], p.db.to_str().unwrap());
    assert_eq!(backup["usage_events"], 1);
    assert_eq!(backup["sources"], 1);
    let sealed = Path::new(backup["snapshot"].as_str().unwrap());
    let restored = p.root.join("restored.sqlite3");
    fs::copy(sealed, &restored)?;
    check_usage(&restored)?;
    assert!(ledger::open_writer(&restored).is_err());
    refused(
        p.command("migrate")
            .arg("--ledger")
            .arg(sealed)
            .arg("--apply"),
    )?;
    success(&mut p.verify(receipt))?;
    let repeat = success(p.run("migrate").arg("--apply"))?;
    assert_eq!(repeat["status"], "already-current");
    assert!(repeat["receipt"].is_null());
    assert_eq!(success(&mut p.run("migrate"))?["would_migrate"], false);
    Ok(())
}

#[test]
fn snapshot_captures_wal_never_clobbers_and_verifies_offline() -> Result<()> {
    let p = Profile::new()?;
    p.seed(false)?;
    let mut db = ledger::open_writer(&p.db)?;
    let tx = db.transaction()?;
    ledger::advance(&tx)?;
    tx.commit()?;
    let dest = p.root.join("save").join("ledger.sqlite3");
    let receipt = dest.with_file_name("snapshot.json");
    let result = success(&mut p.snapshot(&dest))?;
    // The CLI returns an OS-canonical receipt. The embedded manifest must
    // still use ordinary drive paths for the released Python verifier.
    let issued = Path::new(result["receipt"].as_str().unwrap());
    assert_eq!(issued.as_os_str(), receipt.canonicalize()?.as_os_str());
    let bytes = fs::read(&dest)?;
    refused(&mut p.snapshot(&dest))?;
    refused(&mut p.snapshot(&dest.with_file_name("other.sqlite3")))?;
    assert_eq!(bytes, fs::read(&dest)?);
    drop(db);
    fs::remove_file(&p.db)?;
    let check = success(&mut p.verify(issued))?;
    assert_eq!(check["verified"]["source"], p.db.to_str().unwrap());
    assert_eq!(check["verified"]["snapshot"], dest.to_str().unwrap());
    assert_eq!(check["verified"]["ledger_revision"], 18);
    assert_eq!(check["verified"]["usage_events"], 1);
    File::options().write(true).open(&dest)?.set_len(4096)?;
    refused(&mut p.verify(&receipt))?;
    Ok(())
}

#[test]
fn integrity_and_checkpoint_preserve_usage_and_refuse_bad_contracts() -> Result<()> {
    let p = Profile::new()?;
    p.seed(false)?;
    let result = success(&mut p.run("integrity-check"))?;
    assert_eq!(result["integrity_check"], "ok");
    assert_eq!(result["foreign_key_violations"], 0);
    assert_eq!(result["ledger"]["ledger_revision"], 17);
    let check = success(&mut p.run("checkpoint"))?;
    assert_eq!(check["mode"], "passive");
    assert_eq!(check["status"], "best-effort");
    check_usage(&p.db)?;
    ledger::open_writer(&p.db)?
        .execute_batch("update ledger_meta set value='2' where key='accounting_writer_epoch'")?;
    refused(&mut p.run("checkpoint"))?;
    refused(&mut p.run("migrate"))?;
    refused(p.run("migrate").arg("--apply"))?;
    check_usage(&p.db)?;
    p.no_backups()
}

#[test]
fn malformed_or_empty_input_is_never_initialized() -> Result<()> {
    let p = Profile::new()?;
    fs::create_dir_all(p.db.parent().unwrap())?;
    for bytes in [b"".as_slice(), b"not SQLite"] {
        fs::write(&p.db, bytes)?;
        refused(&mut p.run("integrity-check"))?;
        refused(&mut p.run("checkpoint"))?;
        refused(&mut p.run("migrate"))?;
        refused(p.run("migrate").arg("--apply"))?;
        refused(&mut p.snapshot(&p.root.join("save/db")))?;
        assert_eq!(fs::read(&p.db)?, bytes);
        assert!(!p.root.join("save").exists());
        p.no_backups()?;
    }
    Ok(())
}

#[test]
fn missing_guard_is_not_silently_reinstalled() -> Result<()> {
    let p = Profile::new()?;
    p.seed(false)?;
    let db = ledger::open_writer(&p.db)?;
    let guard: String = db.query_row(
        "select name from sqlite_schema where type='trigger' and name glob 'codex_writer_*' limit 1",
        [], |r| r.get(0))?;
    db.execute(&format!("drop trigger {guard}"), [])?;
    drop(db);
    refused(&mut p.run("checkpoint"))?;
    refused(&mut p.run("migrate"))?;
    refused(p.run("migrate").arg("--apply"))?;
    assert!(ledger::open_writer(&p.db).is_err());
    check_usage(&p.db)?;
    p.no_backups()
}

#[test]
fn foreign_key_violation_blocks_check_rehearsal_and_apply() -> Result<()> {
    let p = Profile::new()?;
    p.seed(true)?;
    rusqlite::Connection::open(&p.db)?
        .execute_batch("pragma foreign_keys=off; update ledger_generations set source_id=77")?;
    let before = fs::read(&p.db)?;
    let out = refused(&mut p.run("integrity-check"))?;
    assert!(String::from_utf8_lossy(&out.stderr).contains("foreign-key"));
    refused(&mut p.run("migrate"))?;
    refused(p.run("migrate").arg("--apply"))?;
    refused(&mut p.run("checkpoint"))?;
    assert_eq!(fs::read(&p.db)?, before);
    p.no_backups()
}

#[test]
fn busy_agent_or_parser_blocks_writers() -> Result<()> {
    for legacy in [false, true] {
        let p = Profile::new()?;
        p.seed(legacy)?;
        for name in ["agent.lock", ".usage-ledger.sqlite3.refresh.lock"] {
            let lock = File::options()
                .create_new(true)
                .write(true)
                .open(p.db.with_file_name(name))?;
            lock.try_lock()?;
            if legacy {
                refused(p.run("migrate").arg("--apply"))?;
            } else {
                refused(&mut p.run("checkpoint"))?;
            }
            check_usage(&p.db)?;
            p.no_backups()?;
        }
    }
    Ok(())
}

#[test]
fn requires_sandbox_and_explicit_existing_paths() -> Result<()> {
    let p = Profile::new()?;
    let other = Profile::new()?;
    other.seed(true)?;
    for action in ["checkpoint", "integrity-check", "migrate"] {
        refused(&mut p.run(action))?;
        refused(p.command(action).arg("--ledger").arg(&other.db))?;
    }
    assert!(!p.db.exists());
    p.seed(false)?;
    refused(
        p.run("integrity-check")
            .env_remove("CODEX_USAGE_NATIVE_SANDBOX"),
    )?;
    refused(
        p.command("integrity-check")
            .args(["--ledger", "home/.codex-usage/usage-ledger.sqlite3"]),
    )?;
    refused(&mut p.snapshot(&other.root.join("escape/db")))?;
    // A join on a verbatim Windows path would erase the traversal *in the test*.
    let mut traversal = p.root.clone();
    for component in ["sub", "..", "escape", "db"] {
        traversal
            .as_mut_os_string()
            .push(std::path::MAIN_SEPARATOR_STR);
        traversal.as_mut_os_string().push(component);
    }
    assert!(
        traversal
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    );
    refused(&mut p.snapshot(&traversal))?;
    assert!(!other.root.join("escape").exists() && !p.root.join("escape").exists());
    fs::write(p.root.join(".codex-usage-sandbox"), b"invalid")?;
    refused(&mut p.run("integrity-check"))?;
    Ok(())
}

#[cfg(unix)]
#[test]
fn rejects_aliases_in_database_sidecars_locks_directories_and_receipts() -> Result<()> {
    use std::os::unix::fs::symlink;
    let p = Profile::new()?;
    p.seed(true)?;
    let outside = Profile::new()?;
    outside.seed(true)?;
    let original = fs::read(&outside.db)?;
    let alias = p.root.join("alias");
    symlink(&outside.root, &alias)?;
    refused(&mut p.snapshot(&alias.join("save/db")))?;
    refused(
        p.command("migrate")
            .arg("--ledger")
            .arg(alias.join("home/.codex-usage/usage-ledger.sqlite3"))
            .arg("--apply"),
    )?;
    let linked = p.root.join("linked");
    fs::hard_link(&outside.db, &linked)?;
    refused(
        p.command("migrate")
            .arg("--ledger")
            .arg(&linked)
            .arg("--apply"),
    )?;
    fs::remove_file(&linked)?;
    for name in [
        "usage-ledger.sqlite3-wal",
        "usage-ledger.sqlite3-shm",
        "usage-ledger.sqlite3-journal",
        "agent.lock",
        ".usage-ledger.sqlite3.maintenance.lock",
    ] {
        let other = p.db.with_file_name(name);
        symlink(&outside.db, &other)?;
        refused(p.run("migrate").arg("--apply"))?;
        fs::remove_file(other)?;
    }
    let dest = p.root.join("backup/db");
    success(&mut p.snapshot(&dest))?;
    let receipt = dest.with_file_name("snapshot.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&receipt)?)?;
    data["source"] = serde_json::to_value(&outside.db)?;
    fs::write(&receipt, serde_json::to_vec(&data)?)?;
    refused(&mut p.verify(&receipt))?;
    data["source"] = serde_json::to_value(&p.db)?;
    data["snapshot"] = serde_json::to_value(&outside.db)?;
    fs::write(&receipt, serde_json::to_vec(&data)?)?;
    refused(&mut p.verify(&receipt))?;
    assert_eq!(fs::read(&outside.db)?, original);
    assert!(!outside.root.join("save").exists());
    Ok(())
}
