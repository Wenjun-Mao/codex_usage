//! A compatible 2.x checkpoint has two byte guards but no native language receipt.
use super::*;
use std::{
    fs,
    io::{Seek, SeekFrom, Write},
};

fn foreign(size: u64) -> Fixture {
    let f = setup();
    let path = start(&f);
    append(&path, &[sound("same"), sound("same")]);
    if size > 0 {
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        let padding = size - file.metadata().unwrap().len() - 3;
        file.write_all(&vec![b' '; padding as usize]).unwrap();
        file.write_all(b"{}\n").unwrap();
    }
    legacy(&f);
    f.open()
        .execute_batch(
            "DELETE FROM schema_meta WHERE key GLOB 'native-language-v1:*'
             OR key GLOB 'native-sound-*';",
        )
        .unwrap();
    f
}

fn coverage(f: &Fixture) -> String {
    f.scalar("SELECT json_extract(value,'$.status') FROM ledger_meta WHERE key='audio_coverage_v1'")
}

#[test]
fn verified_python_history_is_recovered_without_a_language_write() {
    for size in [0, 65_537, 131_072] {
        let f = foreign(size);
        let prior: String = f.scalar("SELECT state_json FROM parser_checkpoints");
        f.capture();
        assert_eq!(f.scalar::<i64>(EVENTS), 1);
        assert_eq!(coverage(&f), "complete");
        let rev = f.revision();
        assert_eq!(f.capture()["source_bytes_read"], 0);
        assert_eq!(f.revision(), rev);
        assert_eq!(f.totals(), [100]);
        assert_eq!(f.scalar::<i64>(EVENTS), 1);
        assert_eq!(
            f.scalar::<String>("SELECT state_json FROM parser_checkpoints"),
            prior
        );
        assert_eq!(
            f.scalar::<i64>(
                "SELECT count(*) FROM schema_meta WHERE key GLOB 'native-language-v1:*'"
            ),
            0
        );
    }
}

#[test]
fn unknown_middle_or_changed_guard_does_not_confer_sound_authority() {
    for size in [131_072, 131_073] {
        let f = foreign(size);
        if size == 131_072 {
            let path = f.rollout(THREAD);
            let mut file = fs::OpenOptions::new().write(true).open(path).unwrap();
            let at = file.metadata().unwrap().modified().unwrap();
            file.seek(SeekFrom::Start(65_536)).unwrap();
            file.write_all(b"\t").unwrap();
            file.set_modified(at).unwrap();
        }
        f.capture();
        f.capture();
        assert_eq!(coverage(&f), "partial");
        assert_eq!(f.scalar::<i64>(EVENTS), 0);
        assert_eq!(f.totals(), [100]);
    }
}

#[test]
fn prior_partial_marker_is_revisited_once_without_clearing_unexplained_gaps() {
    let f = foreign(0);
    prior_partial(&f);
    f.capture();
    assert_eq!(coverage(&f), "partial");
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    assert_eq!(f.capture()["source_bytes_read"], 0);
    assert_eq!(f.totals(), [100]);
}

fn prior_partial(f: &Fixture) {
    let db = f.open();
    db.execute_batch("BEGIN").unwrap();
    usage_ledger::audio::install(&db).unwrap();
    db.execute_batch(
        r#"INSERT OR REPLACE INTO ledger_meta VALUES('audio_coverage_v1','{"status":"partial"}');
           INSERT OR REPLACE INTO schema_meta SELECT 'native-sound-covered-v1',
             json_group_object(generation_id, json_object('offset',captured_size,
               'head',head_sha256,'tail',boundary_sha256))
             FROM ledger_generations WHERE status='trusted';
           COMMIT;"#,
    )
    .unwrap();
}

#[test]
fn unrelated_reverse_cursor_survives_compatibility_nomination() {
    let f = setup();
    append(&start(&f), &[sound("older")]);
    let other = f.file(&format!("rollout-2026-10-13T01-00-00-{PAGE}.jsonl"));
    append(
        &other,
        &[
            meta(PAGE),
            turn("turn", "gpt-6.3-astra", 1),
            token(80, 2),
            json!({"type":"response_item","payload":{"type":"function_call_output","output":"x".repeat(4<<20)}}),
        ],
    );
    fs::OpenOptions::new()
        .write(true)
        .open(&other)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_798_145_670))
        .unwrap();
    legacy(&f);
    prior_partial(&f);
    let db = f.open();
    db.execute("DELETE FROM schema_meta WHERE key='native-language-v1:'||(SELECT file_key FROM files WHERE session_id=?)", [THREAD]).unwrap();
    db.execute_batch(
        r#"UPDATE ledger_meta SET value='{"status":"pending"}' WHERE key='audio_coverage_v1';
        INSERT INTO schema_meta SELECT 'native-sound-recovery-v1',
          json_object('pending',json_array(json_array(generation_id,1024)),'partial',json('true'))
          FROM ledger_generations WHERE status='trusted' AND captured_size>1048576;"#,
    )
    .unwrap();
    drop(db);
    // Finishing from 1024 bytes fits; resetting the other cursor to 4 MiB does not.
    let budget = usage_ingest::CaptureLimits {
        batch_bytes: 2 << 20,
        file_bytes: 2 << 20,
    };
    usage_ingest::capture_with_limits(&mut f.open(), &f.home, false, budget, &[]).unwrap();
    assert_eq!(coverage(&f), "partial");
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    assert_eq!(f.capture()["source_bytes_read"], 0);
}

#[test]
fn inconsistent_language_or_malformed_proof_is_not_a_foreign_checkpoint() {
    for sql in [
        "UPDATE usage_records SET total_tokens=total_tokens+1",
        "INSERT INTO schema_meta SELECT 'native-language-v1:'||file_key,'bad' FROM files",
    ] {
        let f = foreign(0);
        f.open().execute_batch(sql).unwrap();
        f.capture();
        f.capture();
        assert_eq!(f.scalar::<i64>(EVENTS), 0);
        assert_eq!(coverage(&f), "partial");
    }
}
