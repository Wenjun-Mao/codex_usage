#![cfg(any(target_os = "linux", target_os = "macos"))]
mod common;
use anyhow::Result;
use common::*;
use serde_json::{Value, json};
use std::{fs, io::Read, os::unix::fs::symlink};
use usage_fleet::{export, merge, write_export};

#[test]
fn projection_and_gzip() -> Result<()> {
    isolated(|dir| {
        let source = fixture(dir, "host")?;
        let before = fs::read(&source)?;
        let data = export(&source, false)?;
        let ids = export(&source, true)?;
        assert_eq!(data["tables"]["generation"].as_array().unwrap().len(), 2);
        assert_eq!(data["tables"]["usage"].as_array().unwrap().len(), 2);
        assert_eq!(data["tables"]["usage"][0][5], ids["turn"][0]);
        assert_eq!(data["tables"]["image"][0][1], ids["image"][0]);
        assert_eq!(data["tables"]["speed"][0][2], ids["response"][0]);
        assert_eq!(data["tables"]["transition"][0][4], "Unknown project");
        assert_eq!(data["image"]["unavailable"], json!({"0":true}));
        let mut plain = vec![];
        write_export(&source, false, false, &mut plain)?;
        assert!(plain.is_ascii());
        assert!(!String::from_utf8_lossy(&plain).contains("SECRET"));
        let mut gzip = vec![];
        write_export(&source, false, true, &mut gzip)?;
        let mut decoded = vec![];
        flate2::read::GzDecoder::new(&gzip[..]).read_to_end(&mut decoded)?;
        assert_eq!(plain, decoded);
        assert_eq!(data, serde_json::from_slice::<Value>(&decoded)?);
        assert_eq!(before, fs::read(source)?);
        Ok(())
    })
}

#[test]
fn combined_and_single() -> Result<()> {
    isolated(|dir| {
        let local = stage(dir)?;
        let before = fs::read(&local)?;
        for (mode, mac, n) in [
            ("remote-a", None, 1),
            ("remote-b", None, 1),
            ("all", Some(local.as_path()), 3),
        ] {
            let response = merge(dir, mode, mac)?;
            assert_eq!(response["projects"].as_array().unwrap().len(), n + 1);
            let path = dir.join(mode).join(LEDGER);
            let db = usage_ledger::open_reader(&path)?;
            let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0));
            assert_eq!(
                count(
                    "select sum(total_tokens) from ledger_usage_events join ledger_generations using(generation_id) where status='trusted'"
                )?,
                810 * n as i64
            );
            assert_eq!(count("select count(*) from ledger_speed_facts")?, n as i64);
            assert_eq!(count("select count(*) from ledger_image_events")?, n as i64);
            assert_eq!(
                count(
                    "select json_extract(value,'$.artifacts_total') from ledger_meta where key='image_backfill_state_v1'"
                )?,
                3 * n as i64
            );
            assert_eq!(
                usage_ledger::revision(&db)?,
                if mac.is_some() { 2 } else { 1 }
            );
            assert_eq!(
                count("select cast(value as integer) from ledger_meta where key='speed_revision'")?,
                1
            );
            assert_eq!(
                count("select count(*) from capture_runs where request_kind='remote-snapshot'")?,
                i64::from(mac.is_none())
            );
            assert!(merge(dir, mode, mac).is_err());
            assert!(export(&path, false).is_err());
        }
        assert_eq!(before, fs::read(local)?);
        Ok(())
    })
}

#[test]
fn managed_copy_merges_once_and_publishes_no_write_capability() -> Result<()> {
    isolated(|dir| {
        let local = stage(dir)?;
        let state = local.parent().unwrap();
        let owner = usage_ledger::CollectorLock::try_acquire(state)?.unwrap();
        drop(owner.startup_managed()?);
        drop(owner);
        let receipt = state
            .read_dir()?
            .map(|e| e.unwrap().path().join("snapshot.json"))
            .find(|p| p.is_file())
            .unwrap();
        let saved = usage_ledger::verify_snapshot(&receipt)?;
        let before = fs::read(&local)?;
        let binding = fs::read(state.join(usage_ledger::ROLLOUT_RECEIPT))?;
        assert_eq!(export(&local, false)?["revision"], 1);
        assert_eq!(
            merge(dir, "all", Some(&local))?["projects"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        let path = dir.join("all").join(LEDGER);
        assert!(!path.with_file_name(usage_ledger::ROLLOUT_RECEIPT).exists());
        let db = usage_ledger::open_writer(&path)?;
        let total: i64 = db.query_row(
            "select sum(total_tokens) from ledger_usage_events
            join ledger_generations using(generation_id) where status='trusted'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(total, 2430);
        assert_eq!(usage_ledger::revision(&db)?, 2);
        assert!(
            db.execute("delete from ledger_models", [])
                .unwrap_err()
                .to_string()
                .contains("no such function: codex_usage_native_v3")
        );
        drop(db);
        assert!(usage_ledger::open_writer(&local).is_err());
        assert!(usage_ledger::open_writer(&receipt.with_file_name("ledger.sqlite3")).is_err());
        assert_eq!(saved, usage_ledger::verify_snapshot(&receipt)?);
        assert_eq!(before, fs::read(&local)?);
        assert_eq!(
            binding,
            fs::read(state.join(usage_ledger::ROLLOUT_RECEIPT))?
        );
        Ok(())
    })
}

#[test]
fn overlap_rolls_back_first_host() -> Result<()> {
    isolated(|dir| {
        let local = stage(dir)?;
        let six: Value = serde_json::from_slice(&fs::read(dir.join("remote-a.json"))?)?;
        let path = dir.join("remote-b.json");
        let seven: Value = serde_json::from_slice(&fs::read(&path)?)?;
        for pointer in [
            "/tables/task/0/0",
            "/tables/usage/0/5",
            "/tables/image/0/1",
            "/tables/speed/0/2",
        ] {
            let mut data = seven.clone();
            *data.pointer_mut(pointer).unwrap() = six.pointer(pointer).unwrap().clone();
            if pointer.contains("usage") {
                let mut fact: Value =
                    serde_json::from_str(data["tables"]["speed"][0][4].as_str().unwrap())?;
                fact["turn_id"] = six["tables"]["usage"][0][5].clone();
                data["tables"]["speed"][0][4] = json!(fact.to_string());
            }
            if pointer.contains("speed") {
                let tables = &mut data["tables"];
                let id = tables["speed"][0][2].clone();
                tables["speed_identity"][0][0] = id.clone();
                let mut payload: Value =
                    serde_json::from_str(tables["speed"][0][4].as_str().unwrap())?;
                payload["response_id"] = id;
                tables["speed"][0][4] = json!(payload.to_string());
            }
            fs::write(&path, data.to_string())?;
            assert_eq!(merge(dir, "all", Some(&local))?, json!({"overlap":true}));
            assert!(!dir.join("all").exists());
        }
        assert_eq!(
            merge(dir, "all", Some(&dir.join("input-remote-a").join(LEDGER)))?,
            json!({"overlap":true})
        );
        Ok(())
    })
}

#[test]
fn reject_malformed_and_incomplete_exports() -> Result<()> {
    isolated(|dir| {
        let local = stage(dir)?;
        let path = dir.join("remote-b.json");
        let original: Value = serde_json::from_slice(&fs::read(&path)?)?;
        for (pointer, value) in [
            ("/capture/1", json!("failed")),
            (
                "/tables/image/0/20",
                json!(r#"{"total_tokens":44,"total_tokens":0}"#),
            ),
            ("/capture/0", json!("nonsense")),
            ("/version", json!(2)),
            ("/tables/usage/0/0", json!(201)),
            ("/tables/usage/0/6", json!(999)),
            ("/tables/usage/0/11", json!(-1)),
            ("/tables/usage/0/10", json!(i64::MAX)),
            ("/tables/speed_identity", json!([])),
            ("/tables/speed_identity/0/3", json!(1)),
            ("/tables/source/1/0", json!(10)),
            ("/tables/image/0/20", json!("{\"SECRET\":42}")),
            ("/tables/project/0/3", json!("[\"/SECRET\"]")),
            ("/tables/usage/1/1", json!(0)),
            ("/tables/speed/0/2", json!("b".repeat(64))),
        ] {
            let mut data = original.clone();
            *data.pointer_mut(pointer).unwrap() = value;
            fs::write(&path, data.to_string())?;
            assert!(merge(dir, "all", Some(&local)).is_err(), "{pointer}");
            assert!(!dir.join("all").exists());
            assert!(dir.read_dir()?.all(|e| {
                !e.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".fleet-")
            }));
        }
        Ok(())
    })
}

#[test]
fn refuse_unsafe_paths() -> Result<()> {
    isolated(|dir| {
        let outside = tempfile::Builder::new().tempdir_in("/tmp")?;
        let other = fixture(outside.path(), "synthetic")?;
        assert!(export(&other, false).is_err());
        assert!(merge(dir, "all", Some(&other)).is_err());
        assert!(merge(outside.path(), "remote-b", None).is_err());
        let local = stage(dir)?;
        let alias = dir.join("alias");
        symlink(&local, &alias)?;
        assert!(export(&alias, false).is_err());
        let link = dir.join("link");
        symlink(dir.join("local"), &link)?;
        assert!(export(&link.join(LEDGER), true).is_err());
        assert!(merge(&link, "remote-a", None).is_err());
        assert!(export(&dir.join("local/../local").join(LEDGER), false).is_err());
        assert!(export(std::path::Path::new("relative"), false).is_err());
        let hard = dir.join("hard");
        fs::hard_link(&local, &hard)?;
        assert!(export(&local, true).is_err());
        fs::remove_file(hard)?;
        let side = local.with_file_name("usage-ledger.sqlite3-wal");
        symlink(&local, &side)?;
        assert!(export(&local, true).is_err());
        assert!(merge(dir, "all", Some(&local)).is_err());
        fs::remove_file(side)?;
        symlink(dir.join("local"), dir.join("all"))?;
        assert!(merge(dir, "all", Some(&local)).is_err());
        assert!(merge(dir, "../local", None).is_err());
        let file = dir.join("remote-a.json");
        fs::remove_file(&file)?;
        symlink(dir.join("remote-b.json"), &file)?;
        assert!(merge(dir, "remote-a", None).is_err());
        Ok(())
    })
}

#[test]
fn committed_wal_untouched() -> Result<()> {
    isolated(|dir| {
        let source = fixture(dir, "host")?;
        let db = usage_ledger::open_writer(&source)?;
        db.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        )?;
        let tx = db.unchecked_transaction()?;
        tx.execute(
            "update ledger_meta set value='42' where key='ledger_revision'",
            [],
        )?;
        tx.commit()?;
        db.close().map_err(|(_, e)| e)?;
        let wal = source.with_file_name("usage-ledger.sqlite3-wal");
        let snapshot = (fs::read(&source)?, fs::read(&wal)?);
        assert!(!snapshot.1.is_empty());
        assert_eq!(export(&source, false)?["revision"], 42);
        assert_eq!(snapshot, (fs::read(&source)?, fs::read(&wal)?));
        Ok(())
    })
}

#[test]
fn exclusive_publication() -> Result<()> {
    isolated(|dir| {
        stage(dir)?;
        let successes = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..2)
                .map(|_| scope.spawn(|| merge(dir, "remote-a", None)))
                .collect();
            workers
                .into_iter()
                .map(|w| w.join().unwrap())
                .filter(Result::is_ok)
                .count()
        });
        assert_eq!(successes, 1);
        let check = usage_ledger::open_reader(&dir.join("remote-a").join(LEDGER))?;
        assert_eq!(usage_ledger::revision(&check)?, 1);
        Ok(())
    })
}

#[test]
fn equivalent_conflicting_and_misattributed_facts() -> Result<()> {
    isolated(|dir| {
        let source = fixture(dir, "host")?;
        let mut data = export(&source, false)?;
        let t = &mut data["tables"];
        let mut copy = t["usage"][0].clone();
        copy[1] = json!(2);
        t["usage"].as_array_mut().unwrap().push(copy);
        t["generation"][0][4] = json!(3);
        let mut duplicate = t["speed"][0].clone();
        duplicate[1] = json!(2);
        let mut fact: Value = serde_json::from_str(duplicate[4].as_str().unwrap())?;
        fact["record_index"] = json!(2);
        duplicate[4] = json!(fact.to_string());
        t["speed"].as_array_mut().unwrap().push(duplicate);
        let file = dir.join("remote-a.json");
        fs::write(&file, data.to_string())?;
        merge(dir, "remote-a", None)?;
        let file = dir.join("remote-b.json");
        data["tables"]["speed"][1][5] = json!("b".repeat(64));
        fs::write(&file, data.to_string())?;
        assert!(merge(dir, "remote-b", None).is_err());
        data["tables"]["speed_identity"][0][3] = json!(1);
        fact["end_ms"] = json!(501.0);
        fact["usage"][5] = json!(42);
        data["tables"]["speed"][1][4] = json!(fact.to_string());
        fs::write(&file, data.to_string())?;
        assert!(merge(dir, "remote-b", None).is_err());
        fact["usage"][5] = json!(700);
        data["tables"]["speed"][1][4] = json!(fact.to_string());
        fs::write(&file, data.to_string())?;
        merge(dir, "remote-b", None)?;
        for (host, conflict) in [("remote-a", 0), ("remote-b", 1)] {
            let db = usage_ledger::open_reader(&dir.join(host).join(LEDGER))?;
            let actual: i64 =
                db.query_row("select conflict from ledger_speed_identities", [], |r| {
                    r.get(0)
                })?;
            assert_eq!(actual, conflict);
        }
        Ok(())
    })
}

#[test]
fn command_arguments_and_default_home() -> Result<()> {
    isolated(|dir| {
        use usage_fleet::run;
        let root = dir.parent().unwrap();
        let database = fixture(root, ".codex")?;
        let db = database.as_os_str().to_owned();
        assert_eq!(
            run(vec!["fleet".into(), "export".into(), "--identities".into()])?,
            0
        );
        assert_eq!(
            run(vec![
                "fleet".into(),
                "export".into(),
                "--database".into(),
                db.clone(),
                "--gzip".into()
            ])?,
            0
        );
        assert!(run(vec!["fleet".into(), "export".into(), "--database".into()]).is_err());
        assert!(run(vec!["fleet".into(), "export".into(), "--unknown".into()]).is_err());
        stage(dir)?;
        let path = dir.as_os_str().to_owned();
        assert!(
            run(vec![
                "fleet".into(),
                "merge".into(),
                path.clone(),
                "all".into()
            ])
            .is_err()
        );
        assert!(
            run(vec![
                "fleet".into(),
                "merge".into(),
                path.clone(),
                "remote-a".into(),
                db
            ])
            .is_err()
        );
        assert_eq!(
            run(vec![
                "fleet".into(),
                "merge".into(),
                path,
                "remote-a".into()
            ])?,
            0
        );
        Ok(())
    })
}
