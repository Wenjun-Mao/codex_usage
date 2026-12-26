#![cfg(any(target_os = "macos", target_os = "linux"))]
#[allow(dead_code)]
mod common;

use anyhow::Result;
use common::{AT, LEDGER, fixture};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::PathBuf,
};
use tempfile::TempDir;
use usage_fleet::{audio_stamp, merge_private};
use usage_ledger::{CollectorLock, open_reader, open_writer, revision};

#[path = "private/boundary.rs"]
mod boundary;
#[path = "private/timestamps.rs"]
mod timestamps;

const STAGE: &str = "fleet-0123456789abcdef0123456789abcdef";
const MAC: &str = "snapshot-fedcba9876543210fedcba9876543210";

fn hash(input: &str) -> String {
    hex::encode(Sha256::digest(input))
}

fn peer(name: &str) -> Value {
    let task = hash(name);
    let project = format!("remote-project:{}", hash("git:shared"));
    json!({
        "version":1, "revision":70, "capture":[AT,"success"],
        "image":{"status":"complete","artifacts_total":3,"tasks_total":2,
            "completed":[0],"unavailable":{"0":true}},
        "tables":{
            "source":[[1,"active",1,AT,0,0]],
            "generation":[[5,1,"trusted",1,1,AT,AT]],
            "project":[[6,project,"Shared","[]",true]],
            "task":[[task,"","root",6,AT,AT]],
            "model":[[7,"gpt-5"]],
            "context":[[8,6,"high","default","[]",true]],
            "usage":[[5,0,AT,1793973600000000_i64,task,"",7,8,"","root",1,0,0,2,0,3]],
            "image":[[5,hash(&format!("image-{name}")),AT,1793973600000000_i64,task,task,
                "root","",6,"generate","succeeded",1,1024,1024,"png","high","gpt-image-2",
                "","gpt-image-2","[]",r#"{"reference_count":2,"text_input_tokens":0}"#]],
            "speed":[],"speed_identity":[],"speed_recovery":[],"transition":[]
        },
        "audio":{"status":"complete","events":[
            [5,hash(&format!("sound-{name}")),hash(&format!("owner-{name}")),
                hash(&format!("receipt-{name}")),123,6,"generate","succeeded",100,0,42,1]
        ]}
    })
}

struct Case {
    _temp: TempDir,
    state: PathBuf,
    stage: PathBuf,
    mac: PathBuf,
    peers: [String; 2],
}

impl Case {
    fn new() -> Result<Self> {
        let temp = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let state = temp.path().canonicalize()?;
        let stage = state.join(STAGE);
        fs::DirBuilder::new().mode(0o700).create(&stage)?;
        let mac = fixture(&state, MAC)?;
        let peers = usage_profile::peers::keys()?;
        for name in &peers {
            fs::write(stage.join(format!("{name}.json")), peer(name).to_string())?;
        }
        Ok(Self {
            _temp: temp,
            state,
            stage,
            mac,
            peers,
        })
    }

    fn all(&self) -> Result<Value> {
        merge_private(&self.state, &self.stage, "all", Some(&self.mac))
    }

    fn input(&self, i: usize) -> PathBuf {
        self.stage.join(format!("{}.json", self.peers[i]))
    }

    fn managed(&self, damage: &str) -> Result<()> {
        // The dashboard receives a detached snapshot with the original guards
        // and bindings, but no external adoption receipt or agent lease.
        let original = fixture(&self.state, "origin")?;
        {
            let owner = CollectorLock::try_acquire(original.parent().unwrap())?.unwrap();
            let (mut db, _lock) = owner.startup_managed()?;
            let tx = db.transaction()?;
            usage_ledger::audio::install(&tx)?;
            tx.execute(
                "insert into ledger_meta values ('audio_coverage_v1',?)",
                [r#"{"status":"pending"}"#],
            )?;
            tx.execute(
                "insert into ledger_audio_events values
                (100,?,?,?,123,34,'generate','succeeded',100,0,42,1)",
                params![hash("local"), hash("owner"), hash("receipt")],
            )?;
            tx.execute_batch(damage)?;
            tx.commit()?;
        }
        fs::copy(original, &self.mac)?;
        Ok(())
    }

    fn clean(&self) -> Result<()> {
        for entry in self.stage.read_dir()? {
            let file = entry?.path();
            assert!(file == self.input(0) || file == self.input(1));
        }
        Ok(())
    }
}

fn number(db: &Connection, sql: &str) -> Result<i64> {
    Ok(db.query_row(sql, [], |row| row.get(0))?)
}

#[test]
fn private_views_keep_project_selection_freshness_and_the_committed_wal() -> Result<()> {
    let case = Case::new()?;
    for name in &case.peers {
        let answer = merge_private(&case.state, &case.stage, name, None)?;
        assert_eq!(
            answer,
            json!({"projects":[{
                "project_key":peer(name)["tables"]["project"][0][1], "project_label":"Shared"
            }]})
        );
        let db = open_reader(&case.stage.join(name).join(LEDGER))?;
        assert_eq!(revision(&db)?, 1);
        assert_eq!(
            number(
                &db,
                "select count(*) from ledger_meta where key='private_fleet_audio_v1'"
            )?,
            0
        );
        let capture: Value = db.query_row(
            "select json_array(request_kind,started_at,completed_at,outcome,ledger_revision) from capture_runs",
            [], |r| r.get(0))?;
        assert_eq!(capture, json!(["remote-snapshot", AT, AT, "success", 1]));
        assert!(merge_private(&case.state, &case.stage, name, None).is_err());
    }
    let mut writer = open_writer(&case.mac)?;
    let mut old_reader = open_reader(&case.mac)?;
    let old = old_reader.transaction()?;
    assert_eq!(revision(&old)?, 1);
    let tx = writer.transaction()?;
    tx.execute(
        "update ledger_meta set value='17' where key='speed_revision'",
        [],
    )?;
    tx.execute(
        "insert into capture_runs(request_kind,started_at,completed_at,outcome,
        ledger_revision,stats_json,error) values ('test',?1,?1,'failed',2,'{}','')",
        [AT],
    )?;
    assert_eq!(usage_ledger::advance(&tx)?, 2);
    tx.commit()?;
    let result = case.all()?;
    assert_eq!(
        result,
        json!({"projects":[
            {"project_key":"tree:snapshot-fedcba9876543210fedcba9876543210","project_label":"/SECRET/Caf\u{e9}"},
            {"project_key":"git:shared","project_label":"Shared"}
        ]})
    );
    assert_eq!(revision(&old)?, 1);
    assert_eq!(revision(&writer)?, 2);
    let output = case.stage.join("all").join(LEDGER);
    assert_eq!(output.parent().unwrap().read_dir()?.count(), 1);
    let db = open_reader(&output)?;
    assert_eq!(revision(&db)?, 3);
    assert_eq!(
        number(
            &db,
            "select cast(value as integer) from ledger_meta where key='speed_revision'"
        )?,
        18
    );
    assert_eq!(
        number(
            &db,
            "select count(*) from capture_runs where outcome='failed'"
        )?,
        1
    );
    assert_eq!(
        number(
            &db,
            "select count(*) from capture_runs where request_kind='remote-snapshot'"
        )?,
        0
    );
    assert_eq!(
        number(
            &db,
            "select sum(total_tokens) from ledger_usage_events join ledger_generations using(generation_id) where status='trusted'"
        )?,
        816
    );
    assert_eq!(
        number(
            &db,
            "select count(*) from ledger_audio_events where project_id=34 and generation_id>202"
        )?,
        2
    );
    assert_eq!(
        number(
            &db,
            "select count(*) from ledger_image_events where project_id=34 and json_extract(usage_json,'$.reference_count')=2"
        )?,
        2
    );
    let meta = |key| {
        db.query_row("select value from ledger_meta where key=?", [key], |r| {
            r.get::<_, Value>(0)
        })
    };
    assert_eq!(meta("private_fleet_audio_v1")?, 1);
    assert_eq!(meta("audio_coverage_v1")?, json!({"status":"partial"}));
    assert_eq!(
        meta("image_backfill_state_v1")?,
        json!({"status":"pending",
        "artifacts_total":9,"tasks_total":6,"completed":[0,1,2],"unavailable":{"0":true,"1":true,"2":true}})
    );
    assert!(case.all().is_err());
    Ok(())
}

#[test]
fn managed_copy_preserves_native_guards_and_binds_remapped_audio() -> Result<()> {
    let case = Case::new()?;
    case.managed("")?;
    let source = fs::read(&case.mac)?;
    case.all()?;
    assert_eq!(source, fs::read(&case.mac)?);
    let output = case.stage.join("all").join(LEDGER);
    assert!(
        !output
            .with_file_name(usage_ledger::ROLLOUT_RECEIPT)
            .exists()
    );
    let mut db = open_writer(&output)?;
    let tx = db.transaction()?;
    let marker: Value = tx.query_row(
        "select value from ledger_meta where key='audio_coverage_v1'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(marker, json!({"status":"pending"}));
    assert_eq!(
        number(
            &tx,
            "select count(*) from ledger_meta where key glob 'native_audio_event_v1:*'"
        )?,
        3
    );
    assert!(audio_stamp(&tx)?.starts_with("audio-bound-v2:"));
    for (prefix, expected) in [("usage_native_v3_*", 108), ("codex_writer_*", 123)] {
        let count: i64 = tx.query_row(
            "select count(*) from sqlite_schema where type='trigger' and name glob ?",
            [prefix],
            |row| row.get(0),
        )?;
        assert_eq!(count, expected);
    }
    for statement in [
        "delete from ledger_models",
        "delete from ledger_audio_events",
    ] {
        let error = tx.execute(statement, []).unwrap_err();
        assert!(error.to_string().contains("codex_usage_native_v3"));
    }
    Ok(())
}

#[test]
fn cannot_import_through_damaged_guards_receipts_or_bindings() -> Result<()> {
    for damage in [
        "update ledger_meta set value=json_set(value,'$.identity','other') where key='native_v3_adopted'",
        "update ledger_meta set value=json_set(value,'$.initial_revision',2) where key='native_v3_adopted'",
        "update ledger_meta set value=json_set(value,'$.adoption','00000000-0000-4000-0000-000000000000') where key='native_v3_adopted'",
        "update ledger_meta set key='native_v3_pending' where key='native_v3_adopted'",
        "delete from ledger_meta where key glob 'native_audio_event_v1:*'",
        "drop trigger usage_native_v3_ledger_meta_insert",
        "drop trigger codex_writer_ledger_meta_insert",
    ] {
        let case = Case::new()?;
        case.managed(damage)?;
        assert!(case.all().is_err(), "{damage}");
        case.clean()?;
    }
    Ok(())
}

#[test]
fn overlapping_last_peer_rolls_back_for_audio_and_nonwinning_image_calls() -> Result<()> {
    let case = Case::new()?;
    let db = open_writer(&case.mac)?;
    db.execute(
        "update ledger_image_events set usage_json=?",
        [json!({
            "image_item_hash":hash("item"),"text_input_tokens":42
        })],
    )?;
    db.execute("insert into ledger_image_events select 2,generation_id,'losing-call','2026-11-06T14:00:00.000001+00:00',
        timestamp_us+1,task_id,root_task_id,usage_role,turn_id,project_id,kind,outcome,output_count,
        output_width,output_height,output_format,quality,model_family,model_variant,model_raw_identity,
        evidence_json,usage_json from ledger_image_events where image_event_id=1", [])?;
    assert_eq!(
        number(
            &db,
            &format!("select count(*) from ({})", usage_ledger::TRUSTED_IMAGES)
        )?,
        1
    );
    drop(db);
    let before = fs::read(&case.mac)?;
    for (pointer, value) in [
        ("/tables/image/0/1", json!(hash("losing-call"))),
        (
            "/tables/task/0/0",
            peer(&case.peers[0])["tables"]["task"][0][0].clone(),
        ),
        (
            "/audio/events/0/1",
            peer(&case.peers[0])["audio"]["events"][0][1].clone(),
        ),
        (
            "/audio/events/0/3",
            peer(&case.peers[0])["audio"]["events"][0][3].clone(),
        ),
    ] {
        let mut next = peer(&case.peers[1]);
        *next.pointer_mut(pointer).unwrap() = value;
        fs::write(case.input(1), next.to_string())?;
        assert_eq!(case.all()?, json!({"overlap":true}));
        case.clean()?;
        assert_eq!(before, fs::read(&case.mac)?);
    }
    Ok(())
}

#[test]
fn no_audio_support_still_marks_combined_and_never_invents_coverage() -> Result<()> {
    let case = Case::new()?;
    for (i, name) in case.peers.iter().enumerate() {
        let mut data = peer(name);
        data.as_object_mut().unwrap().remove("audio");
        fs::write(case.input(i), data.to_string())?;
    }
    case.all()?;
    let mut db = open_reader(&case.stage.join("all").join(LEDGER))?;
    let tx = db.transaction()?;
    let expected = format!("audio-bound-v2:{}", hash("[null,false,false,1]"));
    assert_eq!(audio_stamp(&tx)?, expected);
    Ok(())
}
