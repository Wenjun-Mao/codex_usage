mod common;
use anyhow::Result;
use common::*;
use rusqlite::Connection;
use serde_json::json;
use std::{env, fs, path::PathBuf, process::Command};

#[test]
fn historical_basename_still_requires_schema_eight() -> Result<()> {
    let f = Fixture::new()?;
    let legacy = f.cache.with_file_name("usage-cache-v8.sqlite3");
    make(&legacy, "task", &[80])?;
    assert_eq!(f.plan()?["candidates"][0]["path"], json!(legacy));
    Connection::open(&legacy)?.execute(
        "update schema_meta set value='7' where key='schema_version'",
        [],
    )?;
    assert_eq!(f.plan()?["candidates"], json!([]));
    Ok(())
}

#[test]
fn refresh_lock_and_unsafe_homes() -> Result<()> {
    let f = Fixture::new()?;
    make(&f.cache, "task", &[12])?;
    let lock = usage_ledger::try_lock_refresh(&f.ledger)?;
    assert!(f.run(json!({})).is_err());
    assert!(!f.ledger.exists());
    drop(lock);
    // Preserve the raw request even when the test root is a verbatim drive.
    let mut traversal = f.root.join("bad");
    for component in ["..", "home"] {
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
    assert!(usage_legacy::plan(&f.root, &traversal).is_err());
    assert!(usage_legacy::migrate(&f.root, f.root.parent().unwrap(), &json!({})).is_err());
    assert!(f.run(json!({"task":false})).is_err());
    assert_eq!(f.run(json!({}))?["imported_caches"], 1);
    Ok(())
}

#[test]
fn hardlinked_input_or_embedded_session_path_is_refused() -> Result<()> {
    let f = Fixture::new()?;
    let raw = make(&f.cache, "task", &[12])?;
    let alias = f.root.join("alias");
    fs::hard_link(&f.cache, &alias)?;
    assert!(f.plan().is_err());
    fs::remove_file(&alias)?;
    fs::hard_link(&raw, &alias)?;
    assert!(f.run(json!({})).is_err());
    fs::remove_file(&alias)?;
    let other = Fixture::new()?;
    let db = Connection::open(&f.cache)?;
    db.execute(
        "update files set path=?",
        [other.root.join("rollout.jsonl").to_str()],
    )?;
    drop(db);
    assert!(f.run(json!({})).is_err());
    assert_eq!(f.scalar::<i64>("select count(*) from files")?, 0);
    Ok(())
}

#[cfg(unix)]
#[test]
fn refuses_indirect_ancestors_and_wal_aliases() -> Result<()> {
    use std::os::unix::fs::symlink;
    let f = Fixture::new()?;
    let raw = make(&f.cache, "task", &[12])?;
    let alias = f.root.join("alias");
    symlink(&f.home, &alias)?;
    assert!(usage_legacy::plan(&f.root, &alias).is_err());
    for suffix in ["sqlite3-wal", "sqlite3-shm", "sqlite3-journal"] {
        let path = f.cache.with_extension(suffix);
        symlink(&raw, &path)?;
        assert!(f.plan().is_err());
        fs::remove_file(path)?;
    }
    fs::rename(&raw, f.root.join("held"))?;
    symlink(f.root.join("held"), &raw)?;
    assert!(f.run(json!({})).is_err());
    Ok(())
}

// Run with a process-private environment. Never mutate process variables
// while unrelated tests or collectors could be observing them.
#[test]
fn override_is_confined_and_deduplicated() -> Result<()> {
    const KEY: &str = "LEGACY_TEST_CHILD_ROOT";
    if let Some(root) = env::var_os(KEY) {
        let root = PathBuf::from(root);
        let result = usage_legacy::plan(&root, &root.join("synthetic"));
        if env::var_os("EXPECT_REFUSAL").is_some() {
            assert!(result.is_err())
        } else {
            let plan = result?;
            assert_eq!(plan["candidates"].as_array().unwrap().len(), 1);
            assert_eq!(plan["candidates"][0]["source_kind"], "override");
        }
        return Ok(());
    }
    let f = Fixture::new()?;
    make(&f.cache, "task", &[10])?;
    let outside = Fixture::new()?;
    make(&outside.cache, "other", &[50])?;
    for (path, refused) in [(&f.cache, false), (&outside.cache, true)] {
        let mut cmd = Command::new(env::current_exe()?);
        cmd.current_dir(&f.root)
            .args(["--exact", "override_is_confined_and_deduplicated"])
            .env(KEY, &f.root)
            .env("HOME", &f.root)
            .env("CODEX_HOME", &f.home)
            .env(
                "CODEX_USAGE_LEGACY_CACHE_PATHS",
                env::join_paths([path, path])?,
            );
        if refused {
            cmd.env("EXPECT_REFUSAL", "1");
        }
        let out = cmd.output()?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
    Ok(())
}

#[test]
fn ignores_non_v8_files_but_never_imports_a_ledger() -> Result<()> {
    let f = Fixture::new()?;
    make(&f.cache, "task", &[10])?;
    Connection::open(&f.cache)?.execute(
        "update schema_meta set value='11' where key='schema_version'",
        [],
    )?;
    assert_eq!(f.plan()?["candidates"], json!([]));
    fs::write(&f.cache, "unrecognized")?;
    assert_eq!(f.plan()?["candidates"], json!([]));
    fs::remove_file(&f.cache)?;
    make(&f.cache, "task", &[10])?;
    Connection::open(&f.cache)?.execute("create table ledger_meta(key,value)", [])?;
    assert!(f.run(json!({})).is_err());
    Ok(())
}
