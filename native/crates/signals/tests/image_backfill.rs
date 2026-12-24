#[path = "image_backfill/budget.rs"]
mod budget;
mod common;
#[path = "../../ingest/tests/common/archive.rs"]
mod compressed;

use common::*;
use compressed::archive;
use serde_json::{Value, json};
use std::{fs, path::PathBuf};

const TASK: &str = "11111111-1111-4111-8111-111111111111";
const OTHER: &str = "22222222-2222-4222-8222-222222222222";
const KEY: &str = "image_backfill_state_v1";

fn artifact(f: &Fixture, id: &str, n: usize) -> PathBuf {
    let dir = f.home.join("generated_images").join(id);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("exec-abcdef01-1234-4567-89ab-{n:012}.png"));
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(512_u32.to_be_bytes());
    png.extend(768_u32.to_be_bytes());
    fs::write(&file, png).unwrap();
    file
}

fn receipt(id: &str, n: usize) -> Value {
    json!({"type":"event_msg", "timestamp":"2026-10-08T12:00:02Z",
        "payload":{"type":"item_completed","thread_id":id,"turn_id":"turn-0",
        "item":{"type":"Extension","kind":"image_gen.generation",
            "id":format!("exec-abcdef01-1234-4567-89ab-{n:012}"),"status":"completed",
            "inputImages":[{"path":"PRIVATE"}],"result":"SECRET","revisedPrompt":"SECRET"}}})
}

fn seed(f: &Fixture, state: Value) {
    f.db.execute_batch(
        "DELETE FROM image_operations;
         DELETE FROM ledger_image_events;
         DELETE FROM ledger_meta WHERE key LIKE 'native-images-v1:%'",
    )
    .unwrap();
    f.db.execute(
        "INSERT OR REPLACE INTO ledger_meta VALUES (?,?)",
        (KEY, state),
    )
    .unwrap();
}

fn state(f: &Fixture) -> Value {
    f.scalar("SELECT value FROM ledger_meta WHERE key='image_backfill_state_v1'")
}

fn published(f: &Fixture) -> Value {
    f.scalar(&format!(
        "SELECT json_array(count(*), coalesce(sum(output_count),0),
             coalesce(sum(json_extract(usage_json,'$.reference_count')),0)) FROM ({})",
        usage_ledger::TRUSTED_IMAGES
    ))
}

fn owner(f: &mut Fixture) -> PathBuf {
    let path = f.source(TASK);
    append(&path, &response(0));
    append(
        &path,
        &[receipt(TASK, 1), receipt(TASK, 2), receipt(TASK, 1)],
    );
    artifact(f, TASK, 1);
    artifact(f, TASK, 2);
    // A valid PNG and a receipt for another owner are not usage.
    artifact(f, TASK, 3);
    append(&path, &[receipt(OTHER, 3)]);
    f.capture();
    assert_eq!(published(f), json!([2, 2, 2]));
    path
}

fn missing() -> Value {
    json!({"version":1,"item_receipts":true,"status":"partial","tasks_total":1,
        "unavailable":{(TASK):"missing"}})
}

fn unchanged(f: &mut Fixture) {
    let rev = f.revision();
    let old = state(f);
    let counts = published(f);
    f.reopen();
    f.db.execute_batch(
        "CREATE TEMP TRIGGER guard_image_insert BEFORE INSERT ON ledger_image_events
         BEGIN SELECT RAISE(ABORT,'unexpected replay'); END;
         CREATE TEMP TRIGGER guard_image_update BEFORE UPDATE ON ledger_image_events
         BEGIN SELECT RAISE(ABORT,'unexpected update'); END;",
    )
    .unwrap();
    f.recover();
    assert_eq!(f.revision(), rev);
    assert_eq!(published(f), counts);
    assert_eq!(state(f), old);
    f.ensure_private();
}

#[test]
fn retained_archive_recovers_once_after_relocation_or_stale_checkpoint() {
    for initial in [
        missing(),
        json!({"version":1,"item_receipts":true,"completed":[TASK]}),
        json!({"version":1,"item_receipts":true,"unavailable":{(TASK):"AppendCheckpointMismatch"}}),
        json!({"version":1,"item_receipts":true,"last_served":{(TASK):9},
               "checkpoints":{(TASK):{"byte_offset":100,"source_inode":999}}}),
    ] {
        let mut f = Fixture::new();
        let path = owner(&mut f);
        let zst = archive(&path);
        let dir = f.home.join("archived_sessions");
        fs::create_dir(&dir).unwrap();
        fs::rename(&zst, dir.join(zst.file_name().unwrap())).unwrap();
        f.language();
        assert_eq!(f.scalar::<i64>("SELECT is_missing FROM ledger_sources"), 1);
        seed(&f, initial);
        let speed = f.speed();
        let before = f.revision();
        let event = f.scalar::<i64>("SELECT event_id FROM ledger_usage_events");
        f.reopen();
        f.recover();
        assert_eq!(published(&f), json!([2, 2, 2]));
        assert_eq!(
            f.scalar::<i64>(
                "SELECT count(*) FROM image_operations WHERE output_width=512 AND output_height=768"
            ),
            2
        );
        assert_eq!(f.images()["complete"], true);
        assert_eq!(f.revision(), before + 1);
        assert_eq!(f.speed(), speed);
        assert_eq!(
            f.scalar::<i64>("SELECT event_id FROM ledger_usage_events"),
            event
        );
        assert_eq!(f.scalar::<i64>("SELECT is_missing FROM ledger_sources"), 1);
        assert!(!path.exists());
        unchanged(&mut f);
    }
}

#[test]
fn missing_owner_reappears_after_plain_rename_or_compression() {
    for compressed in [false, true] {
        let mut f = Fixture::new();
        let path = owner(&mut f);
        let parked = f.home.join("parked");
        fs::rename(&path, &parked).unwrap();
        seed(&f, missing());
        f.recover();
        assert_eq!(state(&f)["unavailable"][TASK], "missing");
        assert_eq!(published(&f), json!([0, 0, 0]));
        unchanged(&mut f);
        f.reopen();
        let dir = f.home.join("archived_sessions");
        fs::create_dir(&dir).unwrap();
        let moved = dir.join(path.file_name().unwrap());
        fs::rename(&parked, &moved).unwrap();
        if compressed {
            archive(&moved);
        }
        f.recover();
        assert_eq!(published(&f), json!([2, 2, 2]));
        assert_eq!(f.images()["tasks_completed"], 1);
        unchanged(&mut f);
    }
}

#[test]
fn untrusted_or_ambiguous_archive_and_files_alone_never_create_events() {
    let mut f = Fixture::new();
    let path = f.source(TASK);
    append(&path, &response(0));
    append(&path, &[receipt(TASK, 1)]);
    artifact(&f, TASK, 1);
    let zst = archive(&path);
    f.recover();
    assert_eq!(state(&f)["unavailable"][TASK], "untrusted");
    unchanged(&mut f);
    f.reopen();
    f.source(TASK);
    append(&path, &response(0));
    f.language();
    f.recover();
    assert_eq!(state(&f)["unavailable"][TASK], "ambiguous");
    assert_eq!(published(&f), json!([0, 0, 0]));
    fs::remove_file(zst).unwrap();
    f.recover();
    assert_eq!(f.images()["tasks_completed"], 1);
    assert_eq!(published(&f), json!([0, 0, 0]));
    unchanged(&mut f);
}

#[test]
fn corrupt_or_unbound_frame_is_terminal_until_its_proof_changes() {
    let mut f = Fixture::new();
    let path = owner(&mut f);
    let old = fs::read(&path).unwrap();
    let zst = archive(&path);
    let original = fs::read(&zst).unwrap();
    seed(&f, missing());
    let rev = f.revision();
    let mut bad_checksum = original.clone();
    *bad_checksum.last_mut().unwrap() ^= 1;
    let mut unknown_length = original.clone();
    unknown_length[4] &= 0x7f;
    unknown_length.drain(6..10);
    let mut wrong_length = original.clone();
    wrong_length[6..10].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut huge_window = original.clone();
    huge_window[5] = 0xff;
    for bytes in [
        bad_checksum,
        unknown_length,
        wrong_length,
        huge_window,
        original[..original.len() - 2].to_vec(),
        [original.as_slice(), original.as_slice()].concat(),
    ] {
        f.reopen();
        fs::write(&zst, bytes).unwrap();
        f.recover();
        assert_eq!(state(&f)["unavailable"][TASK], "AppendCheckpointMismatch");
        assert_eq!(published(&f), json!([0, 0, 0]));
        assert_eq!(f.revision(), rev);
        unchanged(&mut f);
    }
    // Valid frame, matching length, different receipt bytes.
    f.reopen();
    let body = String::from_utf8(old).unwrap();
    fs::write(&path, body.replace("000000000002", "000000000004")).unwrap();
    archive(&path);
    f.recover();
    assert_eq!(state(&f)["unavailable"][TASK], "AppendCheckpointMismatch");
    assert_eq!(published(&f), json!([0, 0, 0]));
    fs::write(&zst, original).unwrap();
    f.recover();
    assert_eq!(published(&f), json!([2, 2, 2]));
    unchanged(&mut f);
}

#[test]
fn trusted_pages_deduplicate_across_archived_and_live_generations() {
    let mut f = Fixture::new();
    let dir = f.home.join("sessions");
    let name = format!("rollout-2026-10-08T12-00-00-{TASK}");
    let base = dir.join(format!("{name}.jsonl"));
    let next = dir.join(format!("{name}_{OTHER}.jsonl"));
    let header = |ordinal, history: Value| {
        json!({
        "type":"session_meta","timestamp":"2026-10-08T12:00:00Z","ordinal":ordinal,
        "payload":{"id":TASK,"history_mode":"paginated","history_base":history}})
    };
    let turn = json!({"type":"turn_context","payload":{"turn_id":"turn-0","model":"synthetic"}});
    let count = json!({"type":"event_msg","ordinal":4,"timestamp":"2026-10-08T12:00:04Z",
        "payload":{"type":"token_count","info":{"total_token_usage":{
            "input_tokens":10,"output_tokens":1,"total_tokens":11}}}});
    append(
        &base,
        &[
            header(0, Value::Null),
            turn.clone(),
            receipt(TASK, 1),
            receipt(TASK, 2),
            count,
        ],
    );
    let history = json!({"thread_id":TASK,"end_ordinal_exclusive":5,
        "end_byte_offset":base.metadata().unwrap().len()});
    append(
        &next,
        &[header(5, history), turn, receipt(TASK, 2), receipt(TASK, 3)],
    );
    for n in 1..=3 {
        artifact(&f, TASK, n);
    }
    f.capture();
    assert_eq!(published(&f), json!([3, 3, 3]));
    archive(&base);
    seed(&f, missing());
    f.recover();
    assert_eq!(published(&f), json!([3, 3, 3]));
    assert_eq!(
        f.scalar::<i64>("SELECT count(DISTINCT generation_id) FROM ledger_image_events"),
        2
    );
    assert_eq!(f.images()["tasks_completed"], 1);
    unchanged(&mut f);
}

#[test]
fn archive_requires_a_matching_trusted_parser_owner() {
    let mut f = Fixture::new();
    let path = owner(&mut f);
    archive(&path);
    seed(&f, missing());
    f.db.execute("UPDATE parser_checkpoints SET session_id=?", [OTHER])
        .unwrap();
    f.recover();
    assert_eq!(state(&f)["unavailable"][TASK], "untrusted");
    assert_eq!(published(&f), json!([0, 0, 0]));
    unchanged(&mut f);
    f.reopen();
    f.db.execute("UPDATE parser_checkpoints SET session_id=?", [TASK])
        .unwrap();
    f.recover();
    assert_eq!(published(&f), json!([2, 2, 2]));
    unchanged(&mut f);
}
