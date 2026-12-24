#![cfg(any(target_os = "macos", target_os = "linux"))]
mod common;

use anyhow::Result;
use common::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{fs, io::Read, path::Path};
use usage_fleet::{export, merge, write_export};

fn digest(n: u32) -> String {
    format!("{n:064x}")
}

fn install(path: &Path, status: Option<&str>) -> Result<()> {
    let mut db = usage_ledger::open_writer(path)?;
    let tx = db.transaction()?;
    usage_ledger::audio::install(&tx)?;
    if let Some(status) = status {
        tx.execute(
            "insert into ledger_meta values ('audio_coverage_v1',?)",
            [json!({"status":status}).to_string()],
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn seed(path: &Path, n: u32) -> Result<()> {
    install(path, Some("complete"))?;
    let db = usage_ledger::open_writer(path)?;
    db.execute(
        "insert into ledger_audio_events values
         (100,?1,?2,?3,123,34,'generate','succeeded',100,0,42,1),
         (100,?4,?2,'',124,35,'extend','failed',null,null,null,0),
         (101,?5,?2,?3,125,34,'generate','unverified',null,null,null,0),
         (201,?6,?2,?3,126,35,'lookup','succeeded',null,5,42,1)",
        params![
            digest(n),
            digest(n + 1),
            digest(n + 2),
            digest(n + 3),
            digest(n + 4),
            digest(n + 5)
        ],
    )?;
    Ok(())
}

fn coverage(db: &Connection) -> Result<Option<Value>> {
    Ok(db
        .query_row(
            "select value from ledger_meta where key='audio_coverage_v1'",
            [],
            |row| row.get(0),
        )
        .optional()?)
}

#[test]
fn optional_means_absent_until_both_table_and_marker_exist() -> Result<()> {
    isolated(|dir| {
        let source = fixture(dir, "host")?;
        let original = export(&source, false)?;
        assert!(original.get("audio").is_none());
        let mut before = vec![];
        write_export(&source, false, false, &mut before)?;
        install(&source, None)?;
        let mut after = vec![];
        write_export(&source, false, false, &mut after)?;
        assert_eq!(before, after);
        let db = usage_ledger::open_writer(&source)?;
        db.execute("drop table ledger_audio_events", [])?;
        db.execute(
            "insert into ledger_meta values ('audio_coverage_v1',?)",
            [r#"{"status":"complete"}"#],
        )?;
        drop(db);
        assert_eq!(export(&source, false)?, original);
        install(&source, None)?;
        let mut supported = export(&source, false)?;
        assert_eq!(
            supported.as_object_mut().unwrap().remove("audio"),
            Some(json!({"status":"complete","events":[]}))
        );
        assert_eq!(supported, original);
        Ok(())
    })
}

#[test]
fn copied_rows_and_markers_cannot_borrow_authority_from_peers() -> Result<()> {
    isolated(|dir| {
        let local = stage(dir)?;
        seed(&local, 10)?;
        let remote = dir.join("remote-a.json");
        let legacy = fs::read(&remote)?;
        let mut data: Value = serde_json::from_slice(&legacy)?;
        data["audio"] = json!({"status":"complete","events":[]});
        fs::write(&remote, data.to_string())?;
        let db = usage_ledger::open_writer(&local)?;
        db.execute("delete from ledger_meta where key='audio_coverage_v1'", [])?;
        drop(db);
        assert!(export(&local, false)?.get("audio").is_none());
        assert!(merge(dir, "all", Some(&local)).is_err());
        assert!(!dir.join("all").exists());

        install(&local, Some("complete"))?;
        let db = usage_ledger::open_writer(&local)?;
        let damage = "update ledger_audio_events set owner_hash=owner_hash||char(0)||'SECRET'";
        let err = db.execute(damage, []).unwrap_err();
        assert_eq!(
            err.sqlite_error().unwrap().extended_code,
            rusqlite::ffi::SQLITE_CONSTRAINT_CHECK
        );
        // Simulate a damaged source independently of the current DDL's byte check.
        db.pragma_update(None, "ignore_check_constraints", true)?;
        assert_eq!(db.execute(damage, [])?, 4);
        db.pragma_update(None, "ignore_check_constraints", false)?;
        drop(db);
        let mut bytes = vec![];
        assert!(write_export(&local, false, false, &mut bytes).is_err());
        assert!(bytes.is_empty());
        assert!(merge(dir, "all", Some(&local)).is_err());
        assert!(!dir.join("all").exists());

        let db = usage_ledger::open_writer(&local)?;
        db.execute("drop table ledger_audio_events", [])?;
        drop(db);
        fs::write(&remote, legacy)?;
        merge(dir, "all", Some(&local))?;
        let db = usage_ledger::open_reader(&dir.join("all").join(LEDGER))?;
        assert_eq!(coverage(&db)?, None);
        Ok(())
    })
}

#[test]
fn only_allowlisted_trusted_events_and_original_digests_survive_gzip() -> Result<()> {
    isolated(|dir| {
        let source = fixture(dir, "host")?;
        let ids = export(&source, true)?;
        seed(&source, 10)?;
        let before = fs::read(&source)?;
        let data = export(&source, false)?;
        assert_eq!(
            data["audio"],
            json!({"status":"complete","events":[
                [100,digest(10),digest(11),digest(12),123,34,"generate","succeeded",100,0,42,1],
                [100,digest(13),digest(11),"",124,35,"extend","failed",null,null,null,0]
            ]})
        );
        assert!(data["tables"].get("audio").is_none());
        assert_eq!(export(&source, true)?, ids);
        let mut bytes = vec![];
        write_export(&source, false, true, &mut bytes)?;
        let mut decoded = String::new();
        flate2::read::GzDecoder::new(&bytes[..]).read_to_string(&mut decoded)?;
        assert_eq!(data, serde_json::from_str::<Value>(&decoded)?);
        assert!(!decoded.contains("SECRET") && !decoded.contains("hosttask"));
        assert_eq!(fs::read(&source)?, before);
        Ok(())
    })
}

#[test]
fn merged_audio_remaps_only_foreign_keys_and_preserves_replay_candidates() -> Result<()> {
    isolated(|dir| {
        let local = stage(dir)?;
        seed(&local, 20)?;
        let source = dir.join("input-remote-a").join(LEDGER);
        seed(&source, 10)?;
        let db = usage_ledger::open_writer(&source)?;
        db.execute(
            "update ledger_generations set status='trusted' where generation_id=201",
            [],
        )?;
        db.execute(
            "insert into ledger_audio_events values
             (201,?1,?2,?3,123,34,'generate','succeeded',100,0,42,0),
             (201,?4,?2,?5,127,35,'extend','attempted',180000,2,null,1)",
            params![digest(10), digest(11), digest(12), digest(16), digest(17)],
        )?;
        drop(db);
        let data = export(&source, false)?;
        fs::write(dir.join("remote-a.json"), data.to_string())?;
        let before = fs::read(&local)?;
        for (mode, mac, status) in [
            ("remote-a", None, "complete"),
            ("all", Some(local.as_path()), "partial"),
        ] {
            let response = merge(dir, mode, mac)?;
            assert!(response.get("projects").is_some());
            let db = usage_ledger::open_reader(&dir.join(mode).join(LEDGER))?;
            assert!(usage_ledger::audio::available(&db)?);
            assert_eq!(coverage(&db)?, Some(json!({"status":status})));
            assert!(!db.prepare("pragma foreign_key_check")?.exists([])?);
            let mut query = db.prepare(
                "select json_array(source_key,call_hash,owner_hash,receipt_hash,timestamp_us,project_key,
                        kind,outcome,requested_ms,elapsed_ms,wav_bytes,allow_estimate)
                 from ledger_audio_events join ledger_generations using(generation_id)
                 join ledger_sources using(source_id) join ledger_projects using(project_id)
                 where status='trusted' and source_key like 'fleet:remote-a:%'
                 order by source_id,call_hash",
            )?;
            let actual = query
                .query_map([], |r| r.get::<_, Value>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut expected = data["audio"]["events"].clone();
            for row in expected.as_array_mut().unwrap() {
                row[0] = if row[0] == 100 {
                    json!("fleet:remote-a:10")
                } else {
                    json!("fleet:remote-a:20")
                };
                let project = data["tables"]["project"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|p| p[0] == row[5])
                    .unwrap();
                row[5] = if mac.is_some() && row[5] == 34 {
                    json!("git:shared")
                } else {
                    project[1].clone()
                };
            }
            assert_eq!(actual.len(), 5);
            assert_eq!(json!(actual), expected);
        }
        assert_eq!(fs::read(local)?, before);
        Ok(())
    })
}

#[test]
fn coverage_combines_only_real_sources_including_empty_ones() -> Result<()> {
    isolated(|root| {
        let complete = Some("complete");
        let partial = Some("partial");
        let pending = Some("pending");
        for (here, first, second, expected) in [
            (None, None, None, None),
            (complete, None, None, partial),
            (None, complete, complete, partial),
            (complete, None, complete, partial),
            (complete, complete, complete, complete),
            (complete, pending, complete, pending),
            (pending, complete, partial, partial),
            (pending, pending, None, partial),
        ] {
            let temp = tempfile::tempdir_in(root)?;
            let dir = temp.path();
            let local = stage(dir)?;
            install(&local, here)?;
            for (host, status) in [("remote-a", first), ("remote-b", second)] {
                let path = dir.join(format!("{host}.json"));
                let mut data: Value = serde_json::from_slice(&fs::read(&path)?)?;
                if let Some(status) = status {
                    data["audio"] = json!({"status":status,"events":[]});
                    fs::write(&path, data.to_string())?;
                }
            }
            merge(dir, "all", Some(&local))?;
            let db = usage_ledger::open_reader(&dir.join("all").join(LEDGER))?;
            assert_eq!(coverage(&db)?, expected.map(|s| json!({"status":s})));
        }
        Ok(())
    })
}

#[test]
fn overlapping_audio_rolls_back_the_whole_draft() -> Result<()> {
    isolated(|dir| {
        let local = stage(dir)?;
        seed(&local, 10)?;
        for (host, n) in [("remote-a", 20), ("remote-b", 30)] {
            let source = dir.join(format!("input-{host}")).join(LEDGER);
            seed(&source, n)?;
            fs::write(
                dir.join(format!("{host}.json")),
                export(&source, false)?.to_string(),
            )?;
        }
        let path = dir.join("remote-b.json");
        let original: Value = serde_json::from_slice(&fs::read(&path)?)?;
        for offset in [10, 20] {
            for field in 1..=3 {
                let mut data = original.clone();
                data["audio"]["events"][0][field] = json!(digest(offset + field as u32 - 1));
                fs::write(&path, data.to_string())?;
                assert_eq!(merge(dir, "all", Some(&local))?, json!({"overlap":true}));
                assert!(!dir.join("all").exists());
            }
        }
        // All three include an empty receipt. Absence is not an identity.
        fs::write(path, original.to_string())?;
        merge(dir, "all", Some(&local))?;
        let db = usage_ledger::open_reader(&dir.join("all").join(LEDGER))?;
        assert_eq!(coverage(&db)?, Some(json!({"status":"complete"})));
        Ok(())
    })
}

#[test]
fn invalid_audio_never_publishes_or_echoes_input() -> Result<()> {
    isolated(|dir| {
        let source = fixture(dir, "host")?;
        seed(&source, 10)?;
        let original = export(&source, false)?;
        let reject = |payload: String| -> Result<()> {
            fs::write(dir.join("remote-a.json"), payload)?;
            let error = merge(dir, "remote-a", None).unwrap_err();
            assert_eq!(
                error.to_string(),
                "fleet operation refused: check sandbox, inputs and destination"
            );
            assert!(!dir.join("remote-a").exists());
            assert!(dir.read_dir()?.all(|e| {
                !e.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".fleet-")
            }));
            Ok(())
        };
        for (field, value) in [
            (0, json!(201)),
            (0, json!(100.0)),
            (1, json!("A".repeat(64))),
            (1, json!("a".repeat(63))),
            (2, json!("")),
            (2, json!("g".repeat(64))),
            (3, json!("")),
            (3, json!("/SECRET")),
            (4, json!(0)),
            (5, json!(999)),
            (6, json!("SECRET")),
            (7, json!("complete")),
            (8, json!(0)),
            (8, json!(101)),
            (8, json!(180100)),
            (8, json!("100")),
            (9, json!(-1)),
            (10, json!(null)),
            (10, json!(0)),
            (11, json!(true)),
            (11, json!(2)),
        ] {
            let mut data = original.clone();
            data["audio"]["events"][0][field] = value;
            reject(data.to_string())?;
        }
        let event = &original["audio"]["events"][0];
        let mut extra = event.as_array().unwrap().clone();
        extra.push(json!("SECRET"));
        for audio in [
            json!(null),
            json!(["complete", []]),
            json!({"status":"complete"}),
            json!({"status":"unknown","events":[]}),
            json!({"status":"complete","events":[],"price":1}),
            json!({"status":"complete","events":[event, event]}),
            json!({"status":"complete","events":[extra]}),
            json!({"status":"complete","events":[[100]]}),
        ] {
            let mut data = original.clone();
            data["audio"] = audio;
            reject(data.to_string())?;
        }
        reject(original.to_string().replace(
            r#""status":"complete""#,
            r#""status":"pending","status":"complete""#,
        ))?;
        reject(
            json!([
                1,
                original["revision"],
                original["capture"],
                original["image"],
                original["tables"],
                original["audio"]
            ])
            .to_string(),
        )?;
        let mut data = original.clone();
        data["tables"]["audio"] = data.as_object_mut().unwrap().remove("audio").unwrap();
        reject(data.to_string())?;
        Ok(())
    })
}
