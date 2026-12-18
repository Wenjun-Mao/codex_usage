mod common;
use common::*;
use serde_json::json;
use std::{
    fs,
    io::{Seek, SeekFrom, Write},
};

const SLICE: u64 = 16 * 1024 * 1024;

#[test]
fn paginated_counter_anchor_matches_trusted_ordinal_with_or_without_predecessor() {
    let task = "11111111-1111-4111-8111-111111111111";
    let physical = "22222222-2222-4222-8222-222222222222";
    for gap in [true, false] {
        let mut f = Fixture::new();
        let base = f
            .home
            .join(format!("sessions/rollout-2026-10-08T12-00-00-{task}.jsonl"));
        let page = f.home.join(format!(
            "sessions/rollout-2026-10-08T12-00-00-{task}_{physical}.jsonl"
        ));
        let mut header = json!({"type":"session_meta","ordinal":0,"timestamp":"2026-10-08T12:00:00Z",
            "payload":{"id":task,"history_mode":"paginated","cwd":"/synthetic/project"}});
        let numbered = |n: i64, start: i64| {
            let mut rows = response(n);
            for (i, row) in rows.iter_mut().enumerate() {
                row["ordinal"] = json!(start + i as i64)
            }
            rows
        };
        append(&base, &[header.clone()]);
        append(&base, &numbered(0, 1));
        header["ordinal"] = json!(7);
        header["payload"]["history_base"] = json!({"thread_id":task,"end_ordinal_exclusive":7,
            "end_byte_offset":base.metadata().unwrap().len()});
        if gap {
            fs::remove_file(&base).unwrap()
        }
        append(&page, &[header]);
        append(&page, &numbered(1, 8));
        append(&page, &numbered(2, 14));
        f.capture();
        let expected = if gap { 1 } else { 3 };
        assert_eq!(
            f.scalar::<i64>("SELECT count(*) FROM ledger_usage_events"),
            expected
        );
        assert_eq!(
            f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts WHERE reason=''"),
            expected,
            "gap={gap}: {}",
            f.speed()
        );
        assert_eq!(
            f.scalar::<i64>(
                "SELECT record_index FROM ledger_speed_facts WHERE response_id='response-2'"
            ),
            if gap { 0 } else { 1 }
        );
        f.reopen();
        append(&page, &numbered(3, 20));
        f.capture();
        assert_eq!(
            f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts WHERE reason=''"),
            expected + 1
        );
    }
}

#[test]
fn long_payload_drains_then_only_new_tail_is_read() {
    let mut f = Fixture::new();
    let p = f.source("task");
    let mut rows = response(0);
    rows[3]["payload"]["content"] = json!([{"text":"PRIVATE".repeat(2_450_000)}]);
    rows[3]["payload"]["internal_chat_message_metadata_passthrough"] = json!({"turn_id":"turn-0"});
    append(&p, &rows);
    drop(rows);
    // The language writer must stop at its 16 MiB quantum, even on a row
    // the timing decoder drains. The scheduler then resumes that cursor.
    let first = usage_ingest::capture(&mut f.db, &f.home, false).unwrap();
    assert_eq!(first["baseline_pending"], true);
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_usage_events"),
        0
    );
    let second = usage_ingest::capture(&mut f.db, &f.home, false).unwrap();
    assert_eq!(second["baseline_pending"], false);
    assert!(second["source_bytes_read"].as_u64().unwrap() < 640 * 1024);
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_usage_events"),
        1
    );
    let rev = f.revision();
    let stats = f.recover();
    assert_eq!(stats["sources"], 2, "{stats}");
    assert_eq!(f.reason(), "");
    assert_eq!(f.revision(), rev);
    f.ensure_private();
    f.reopen();
    append(&p, &response(1));
    let incremental = f.capture();
    assert_eq!(incremental["sources"], 1);
    assert!(
        incremental["source_bytes"].as_u64().unwrap() < 640 * 1024,
        "{incremental}"
    );
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts WHERE reason=''"),
        2
    );
    f.ensure_private();
}

#[test]
fn missing_history_changes_coverage_but_keeps_promoted_facts() {
    let mut f = Fixture::new();
    let path = f.source("available");
    append(&path, &response(0));
    f.capture();
    fs::remove_file(path).unwrap();
    let old = f.source("missing");
    append(&old, &response(0));
    f.language();
    fs::remove_file(old).unwrap();
    f.db.execute(
        "DELETE FROM schema_meta WHERE key LIKE 'native-language-v1:%'",
        [],
    )
    .unwrap();
    let rev = f.revision();
    assert_eq!(f.recover()["sources"], 1);
    assert_eq!(f.speed()["reasons"], json!({"missing_source":1}));
    assert_eq!(f.speed()["complete"], 1);
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts"),
        1
    );
    assert_eq!(f.revision(), rev);
    assert_eq!(f.recover()["source_opens"], 0);
}

#[test]
fn changed_source_guard_cannot_promote() {
    let mut f = Fixture::new();
    let path = f.source("changed");
    append(&path, &response(0));
    f.language();
    let mut file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.seek(SeekFrom::Start(17)).unwrap();
    file.write_all(b"X").unwrap();
    let rev = f.revision();
    let observed = f.recover();
    assert!(observed["source_bytes"].as_u64().unwrap() > 0);
    assert_eq!(
        f.speed()["reasons"],
        json!({"unverifiable_or_oversize_source":1})
    );
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts"),
        0
    );
    assert_eq!(f.revision(), rev);
}

#[test]
fn historical_work_is_fair_and_bounded_on_restart() {
    let mut f = Fixture::new();
    for id in ["one", "two", "three", "four", "five"] {
        let mut rows = response(0);
        rows[4]["payload"]["response_id"] = json!(id);
        append(&f.source(id), &rows);
    }
    f.language();
    f.db.execute(
        "DELETE FROM schema_meta WHERE key LIKE 'native-language-v1:%'",
        [],
    )
    .unwrap();
    let before = f.revision();
    let stats = f.recover();
    assert_eq!(stats["sources"], 3);
    assert!(stats["source_bytes"].as_u64().unwrap() <= 3 * (SLICE + 640 * 1024));
    assert_eq!(f.speed()["pending"], 2);
    assert_eq!(f.speed()["complete"], 3);
    f.reopen();
    assert_eq!(f.recover()["sources"], 2);
    assert_eq!(f.speed()["pending"], 0);
    assert_eq!(f.speed()["complete"], 5);
    assert_eq!(f.revision(), before);
}

#[test]
fn metadata_after_ignored_content_still_invalidates() {
    let mut f = Fixture::new();
    let mut rows = response(0);
    rows[3]["payload"]["content"] = json!([{"text":"PRIVATE".repeat(2000)}]);
    rows[3]["payload"]["internal_chat_message_metadata_passthrough"] =
        json!({"turn_id":"another-turn"});
    append(&f.source("task"), &rows);
    f.capture();
    assert_eq!(f.reason(), "mixed_or_missing_output_timestamp");
    f.ensure_private();
}

#[test]
#[cfg(unix)]
fn path_alias_is_allowed_only_above_the_owned_directory() {
    use std::os::unix::fs::symlink;
    let mut f = Fixture::new();
    let alias = tempfile::tempdir().unwrap();
    let home = alias.path().join("alias");
    symlink(&f.home, &home).unwrap();
    f.home = home;
    let p = f.source("task");
    append(&p, &response(0));
    f.capture();
    assert_eq!(f.reason(), "");
    let bad = f.source("other");
    append(&bad, &response(0));
    f.language();
    let moved = alias.path().join("other");
    fs::rename(&bad, &moved).unwrap();
    symlink(&moved, &bad).unwrap();
    f.recover();
    assert_eq!(f.speed()["reasons"]["unverifiable_or_oversize_source"], 1);
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts"),
        1
    );
}

#[test]
fn unrelated_append_preserves_speed_caches() {
    let mut f = Fixture::new();
    let path = f.source("task");
    append(&path, &response(0));
    f.capture();
    let before = f.speed();
    f.db.execute_batch("INSERT INTO speed_report_cache VALUES ('k','{}'); INSERT INTO speed_html_cache VALUES ('k','html')").unwrap();
    append(
        &path,
        &[json!({"type":"event_msg","payload":{"type":"user_message","message":"PRIVATE"}})],
    );
    let result = f.capture();
    assert_eq!(result["changed"], false);
    assert_eq!(before, f.speed());
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM speed_report_cache"),
        1
    );
    assert_eq!(f.scalar::<i64>("SELECT count(*) FROM speed_html_cache"), 1);
    append(&path, &response(1));
    f.capture();
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM speed_report_cache"),
        0
    );
    assert_eq!(f.scalar::<i64>("SELECT count(*) FROM speed_html_cache"), 0);
    f.ensure_private();
}

#[test]
fn bounded_inventory_counts_unvisited_missing_sources_as_pending() {
    let mut f = Fixture::new();
    f.db.execute_batch("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<400)
        INSERT INTO ledger_sources(source_id,source_key,path,session_dir,storage_state,source_device,
          source_inode,size_bytes,mtime_ns,last_seen_at,is_missing,is_stale,stale_reason,error)
        SELECT i,'source-'||i,'missing-'||i,'sessions','active','1','1',100,0,'',1,0,'','' FROM n;
        INSERT INTO ledger_generations(source_id,generation_key,generation_number,status,captured_size,
          captured_mtime_ns,head_sha256,boundary_sha256,record_count,captured_at)
        SELECT source_id,'initial',1,'trusted',100,0,'','',1,'' FROM ledger_sources").unwrap();
    let stats = f.recover();
    assert_eq!(stats["sources"], 3);
    assert_eq!(stats["source_opens"], 0);
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM speed_recovery"),
        3 * 128
    );
    assert_eq!(f.speed()["pending"], 397);
    assert_eq!(f.speed()["reasons"], json!({"missing_source":3}));
    f.reopen();
    f.recover();
    assert_eq!(f.scalar::<i64>("SELECT count(*) FROM speed_recovery"), 400);
    assert_eq!(f.speed()["pending"], 394);
}

#[test]
fn never_cross_the_captured_extent() {
    let mut f = Fixture::new();
    let path = f.source("task");
    append(&path, &response(0));
    f.language();
    append(&path, &response(1));
    f.recover();
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts"),
        1
    );
    f.capture();
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts"),
        2
    );
}
