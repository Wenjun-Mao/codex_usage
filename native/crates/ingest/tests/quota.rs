mod common;
use common::*;
use serde_json::{Value, json};

fn quota(percent: i64) -> Value {
    json!({"type":"event_msg","timestamp":TIME,"payload":{"type":"token_count",
 "info":{"total_token_usage":null},"rate_limits":{"plan_type":"pro",
 "primary":{"used_percent":percent,"window_minutes":300,"resets_at":2000000000}}}})
}

#[test]
fn interior_quota_only_event_and_append_share_the_trusted_checkpoint() {
    let f = setup();
    let path = f.file("quota.jsonl");
    let body =
        json!({"type":"response_item","payload":{"type":"message","text":"z".repeat(400_000)}});
    append(
        &path,
        &[
            meta("quota"),
            token(100, 1),
            body.clone(),
            quota(18),
            body,
            token(125, 2),
        ],
    );
    assert_eq!(f.capture()["files_full_parsed"], 1);
    assert_eq!(f.totals(), [100, 25]);
    let count = "select count(*) from quota_cache where file_key='quota'";
    assert_eq!(f.scalar::<i64>(count), 1);
    assert_eq!(
        f.scalar::<f64>("select json_extract(observation_json,'$.used_percent') from quota_cache"),
        18.0
    );
    f.open().execute("delete from quota_cache", []).unwrap();
    append(&path, &[quota(26), token(134, 3)]);
    let mut db = f.open();
    db.execute_batch("create temp trigger stop before insert on ledger_usage_events begin select raise(abort,'test rollback');end").unwrap();
    assert!(usage_ingest::capture(&mut db, &f.home, false).is_err());
    drop(db);
    assert_eq!(f.scalar::<i64>(count), 0);
    assert_eq!(f.capture()["files_appended"], 1);
    assert_eq!(f.totals(), [100, 25, 9]);
    assert_eq!(f.scalar::<i64>(count), 1);
    assert_eq!(
        f.scalar::<f64>("select json_extract(observation_json,'$.used_percent') from quota_cache"),
        26.0
    );
    assert_eq!(f.capture()["source_bytes_read"], 0);
    assert_eq!(f.scalar::<i64>(count), 1);
}
