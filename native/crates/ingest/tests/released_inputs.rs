//! Synthetic pre-upgrade records. Restore data, never code, from the historical
//! schema. Rebind paths and physical metadata for this disposable home. Never
//! regenerate the old accounting rows using the implementation being tested.
mod common;
use common::*;
use rusqlite::{params_from_iter, types::Value as Sql};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use usage_ingest::{CaptureLimits, capture_with_limits};

fn rebind(db: &rusqlite::Connection) {
    let rows = db
        .prepare("select path,file_key from files")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    for (path, key) in rows {
        let file = fs::File::open(&path).unwrap();
        let info = file.metadata().unwrap();
        #[cfg(unix)]
        let (dev, id) = {
            use std::os::unix::fs::MetadataExt;
            (info.dev(), info.ino())
        };
        #[cfg(windows)]
        let (dev, id) = usage_profile::windows::file_id(&file).unwrap();
        let stamp = info
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos() as i64;
        db.execute(
            "update files set mtime_ns=? where file_key=?",
            rusqlite::params![stamp, key],
        )
        .unwrap();
        db.execute(
            "update parser_checkpoints set source_device=?,source_inode=? where file_key=?",
            rusqlite::params![dev.to_string(), id.to_string(), key],
        )
        .unwrap();
        db.execute("update ledger_sources set source_device=?,source_inode=?,mtime_ns=? where source_key=?",rusqlite::params![dev.to_string(),id.to_string(),stamp,key]).unwrap();
        db.execute("update ledger_generations set captured_mtime_ns=? where source_id=(select source_id from ledger_sources where source_key=?)",rusqlite::params![stamp,key]).unwrap();
    }
}

fn restore(f: &Fixture, source: &str, cache_only: bool) {
    let data: Value = serde_json::from_str(source).unwrap();
    let home = f.home.clone();
    for (name, bytes) in data["files"].as_object().unwrap() {
        let p = home.join(name);
        assert!(
            p.parent() == Some(&home.join("sessions"))
                || p.parent() == Some(&home.join("archived_sessions"))
        );
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, bytes.as_str().unwrap()).unwrap();
    }
    let rows = data["rows"].as_object().unwrap();
    let path = rows["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x[0] == "@PATH_KEY@")
        .map_or("", |row| row[1].as_str().unwrap());
    assert!(!path.is_empty() || !source.contains("@PATH_KEY@"));
    let path = path
        .replace("@HOME@", home.to_str().unwrap())
        .replace('\\', "/");
    #[cfg(windows)]
    let path = path.to_lowercase();
    let fallback = format!("codex-usage:fallback:path:{:x}", Sha256::digest(path));
    let cell = |value: &Value| match value {
        Value::Null => Sql::Null,
        Value::Number(n) if n.is_i64() => Sql::Integer(n.as_i64().unwrap()),
        Value::Number(n) => Sql::Real(n.as_f64().unwrap()),
        Value::String(s) if s.starts_with("@HOME@/") => Sql::Text(
            home.join(s[7..].replace('/', std::path::MAIN_SEPARATOR_STR))
                .to_str()
                .unwrap()
                .to_string(),
        ),
        Value::String(s) => Sql::Text(s.replace("@PATH_KEY@", &fallback)),
        _ => panic!("unexpected field"),
    };
    let mut db = f.open();
    let tx = db.transaction().unwrap();
    tx.execute_batch("pragma defer_foreign_keys=on").unwrap();
    for (name, table) in rows {
        assert!(name.bytes().all(|c| c == b'_' || c.is_ascii_lowercase()));
        if cache_only && name.starts_with("ledger_") {
            continue;
        }
        for row in table.as_array().unwrap() {
            let values = row.as_array().unwrap();
            let query = format!(
                "insert or replace into {name} values({})",
                vec!["?"; values.len()].join(",")
            );
            tx.execute(&query, params_from_iter(values.iter().map(&cell)))
                .unwrap();
        }
    }
    rebind(&tx);
    tx.commit().unwrap();
}

#[test]
fn legacy_overlap_selects_one_owner_then_recovers_from_raw_history() {
    for mode in [
        "winner",
        "conflict",
        "cache_only",
        "fallback",
        "active_return",
    ] {
        let f = setup();
        restore(
            &f,
            include_str!("fixtures/overlap.json"),
            mode == "cache_only",
        );
        let page = f.rollout(PAGE);
        let mirror = f
            .home
            .join("archived_sessions")
            .join(page.file_name().unwrap());
        std::fs::rename(&mirror, f.home.join("held")).unwrap();
        if mode == "fallback" {
            f.capture();
            assert_eq!(f.totals().iter().sum::<i64>(), 200);
        }
        if matches!(mode, "conflict" | "fallback") {
            f.open().execute("update usage_records set turn_id='other' where file_key=(select file_key from files where path=?)",
                [page.to_str().unwrap()]).unwrap();
        }
        f.capture();
        assert_eq!(
            f.totals().iter().sum::<i64>(),
            if mode == "conflict" { 100 } else { 200 },
            "{mode}"
        );
        let revision = f.revision();
        f.capture();
        assert_eq!(revision, f.revision(), "{mode}");
        if mode == "active_return" {
            assert_eq!(f.scalar::<i64>("select count(*) from ledger_sources where is_stale=1 and stale_reason like '%shorter_than_retained_prefix'"),1);
            let page = f.rollout(PAGE);
            std::fs::copy(f.home.join("held"), &page).unwrap();
            let remaining = f.capture();
            assert_eq!(remaining["file_errors"], 0, "{remaining}");
            assert_eq!(f.totals().iter().sum::<i64>(), 200);
            assert_eq!(
                f.scalar::<i64>("select count(*) from ledger_generations"),
                4
            );
            assert_eq!(
                f.scalar::<i64>("select count(*) from ledger_sources where is_stale"),
                0
            );
            assert_eq!(
                f.scalar::<String>(
                    "select path from files where file_key like 'codex-usage:page:%'"
                ),
                page.to_str().unwrap()
            );
            assert_eq!(f.capture()["source_bytes_read"], 0);
        }
        if mode == "winner" {
            std::fs::rename(f.home.join("held"), mirror).unwrap();
            let v = f.capture();
            assert_eq!(v["file_errors"], 0, "{v}");
            assert_eq!(f.totals().iter().sum::<i64>(), 200);
            assert_eq!(
                f.scalar::<i64>("select count(*) from parser_checkpoints"),
                2
            );
            let file = f
                .home
                .join("archived_sessions")
                .join(page.file_name().unwrap());
            assert_sound_only(&f, &f.capture(), &file.metadata().unwrap());
        }
    }
}

#[test]
fn legacy_logical_slot_stays_visible_until_physical_rebuild_commits() {
    let f = setup();
    restore(&f, include_str!("fixtures/logical.json"), false);
    assert_eq!(f.totals().iter().sum::<i64>(), 250);
    let mut count = 0;
    for _ in 0..12 {
        let v = capture_with_limits(
            &mut f.open(),
            &f.home,
            false,
            CaptureLimits {
                file_bytes: 480,
                batch_bytes: 1600,
            },
            &[],
        )
        .unwrap();
        if v["baseline_pending"] == false {
            break;
        }
        assert_eq!(f.totals().iter().sum::<i64>(), 250);
        count += 1;
    }
    assert!(count > 0);
    assert_eq!(f.totals().iter().sum::<i64>(), 150);
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_meta where key glob 'source-rebuild:*'"),
        1
    );
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_generations where status='superseded'"),
        1
    );
    assert_eq!(f.capture()["file_errors"], 0);
}

// The legacy writer knows nothing about Sound. Its handoff must not
// reparse language or reread an already checked boundary on the next pass.
fn assert_sound_only(f: &Fixture, v: &serde_json::Value, source: &std::fs::Metadata) {
    let launch = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_797_984_000);
    let guard = if source.modified().unwrap() >= launch {
        source.len()
    } else {
        0
    };
    assert!(source.len() <= 64 * 1024);
    assert_eq!(v["file_errors"], 0);
    assert_eq!(v["files_parsed"], 0);
    assert_eq!(v["history_bytes"], guard);
    assert_eq!(v["parse_bytes"], guard);
    assert_eq!(v["source_bytes_read"], 2 * guard);
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_audio_events"),
        0
    );
    let rev = f.revision();
    let again = f.capture();
    assert_eq!(again["source_bytes_read"], 0);
    assert_eq!(again["file_errors"], 0);
    assert_eq!(f.revision(), rev);
}

// Unmodified 2.14.0 capture followed by a second capture with the file
// absent. Only the home, physical stamps and file identity are rebound.
#[test]
fn missing_released_transition_set_is_restored_only_with_its_owner() {
    for mode in [
        "returned",
        "previous-refusal",
        "present",
        "changed",
        "bad-receipt",
    ] {
        let f = setup();
        restore(&f, include_str!("fixtures/missing-2.14.json"), false);
        assert_eq!(
            f.scalar::<i64>("select next_candidate_index from parser_checkpoints"),
            1
        );
        assert_eq!(
            f.scalar::<i64>("select count(*) from transition_candidates"),
            0
        );
        assert_eq!(f.totals(), [1234]);
        let edit = match mode {
            "previous-refusal" => {
                "update files set is_missing=0,missing_since=null,
                error='stale append checkpoint: inconsistent stored generation';
                update ledger_sources set is_missing=0,is_stale=1,missing_since=null,
                stale_reason='stale append checkpoint: inconsistent stored generation'"
            }
            "present" => "update session_metadata set is_missing=0",
            "changed" => {
                "update usage_records set total_tokens=1233,input_tokens=999;
                update ledger_usage_events set total_tokens=1233,input_tokens=999"
            }
            "bad-receipt" => {
                "insert into schema_meta select 'native-language-v1:'||file_key,'broken' from files"
            }
            _ => "select 1",
        };
        f.open().execute_batch(edit).unwrap();
        let old = f.totals();
        let allow = matches!(mode, "returned" | "previous-refusal");
        let stats = f.capture();
        assert_eq!(stats["file_errors"], i32::from(!allow), "{mode}: {stats}");
        assert_eq!(f.totals(), old);
        assert_eq!(
            f.scalar::<i64>("select count(*) from transition_candidates"),
            i64::from(allow)
        );
        assert_eq!(
            f.scalar::<i64>("select count(*) from ledger_generations where status='superseded'"),
            i64::from(allow)
        );
        if allow {
            assert_eq!(
                f.scalar::<String>("select raw_path from transition_candidates"),
                "/work/working"
            );
            assert_eq!(
                f.scalar::<i64>("select is_missing from session_metadata"),
                0
            );
            let again = f.capture();
            assert_eq!(again["file_errors"], 0);
            assert_eq!(again["source_bytes_read"], 0);
            assert_eq!(f.totals(), [1234]);
        }
    }
}
