#[path = "opening/archive.rs"]
mod archive;
mod common;
use common::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

const TASK: &str = "11111111-1111-4111-8111-111111111111";
const PAGE: &str = "22222222-2222-4222-8222-222222222222";

fn numbered(n: i64, start: i64) -> Vec<Value> {
    let mut rows = response(n);
    for (i, row) in rows.iter_mut().enumerate() {
        row["ordinal"] = json!(start + i as i64);
    }
    rows
}

fn paginated(f: &mut Fixture, zero: bool) -> PathBuf {
    let base = f
        .home
        .join(format!("sessions/rollout-2026-10-08T12-00-00-{TASK}.jsonl"));
    let page = f.home.join(format!(
        "sessions/rollout-2026-10-08T12-00-00-{TASK}_{PAGE}.jsonl"
    ));
    let mut header = json!({"type":"session_meta","ordinal":0,"timestamp":"2026-10-08T12:00:00Z",
        "payload":{"id":TASK,"history_mode":"paginated","cwd":"/synthetic/project"}});
    append(&base, &[header.clone()]);
    append(&base, &numbered(0, 1));
    header["ordinal"] = json!(7);
    header["payload"]["history_base"] = json!({"thread_id":TASK,"end_ordinal_exclusive":7,
        "end_byte_offset":base.metadata().unwrap().len()});
    append(&page, &[header]);
    let mut next = numbered(1, 9);
    if zero {
        let mut repeated = response(0).pop().unwrap();
        repeated["ordinal"] = json!(8);
        repeated["timestamp"] = next[5]["timestamp"].clone();
        append(&page, &[repeated]);
        let stamp = next[5]["timestamp"].clone();
        for row in &mut next {
            row["timestamp"] = stamp.clone();
        }
    }
    append(&page, &next);
    f.language();
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_usage_events"),
        2
    );
    page
}

// Exercise the optional receipt independently of how ingest obtained its
// ancestor (plain predecessor or guarded archive restoration).
fn bind(f: &Fixture, corrupt: bool) {
    let key = format!("codex-usage:page:{PAGE}");
    let mut state: Value =
        f.db.query_row(
            "SELECT state_json FROM parser_checkpoints WHERE file_key=?",
            [&key],
            |r| r.get(0),
        )
        .unwrap();
    state["history_opening_usage"] = json!({"input_tokens":100,"cached_input_tokens":20,
        "cache_write_input_tokens":5,"output_tokens":600,"reasoning_output_tokens":200,"total_tokens":700});
    state.sort_all_objects();
    let raw = state.to_string();
    let digest = if corrupt {
        "wrong".into()
    } else {
        hex::encode(Sha256::digest(raw.as_bytes()))
    };
    f.db.execute(
        "UPDATE parser_checkpoints SET state_json=? WHERE file_key=?",
        (&raw, &key),
    )
    .unwrap();
    f.db.execute(
        "UPDATE schema_meta SET value=json_set(value,'$.state_digest',?) WHERE key=?",
        (digest, format!("native-language-v1:{key}")),
    )
    .unwrap();
}

#[test]
fn verified_opening_distinguishes_a_tied_zero_from_a_real_first_response() {
    for zero in [true, false] {
        let mut f = Fixture::new();
        let path = paginated(&mut f, zero);
        bind(&f, false);
        let rev = f.revision();
        f.recover();
        assert_eq!(f.revision(), rev);
        assert_eq!(f.speed()["complete"], 2, "{}", f.speed());
        assert_eq!(
            f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts WHERE reason=''"),
            2
        );
        assert_eq!(
            f.scalar::<i64>(
                "SELECT record_index FROM ledger_speed_facts WHERE response_id='response-1'"
            ),
            0
        );
        f.reopen();
        append(&path, &numbered(2, 15));
        f.capture();
        assert_eq!(
            f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts WHERE reason=''"),
            3
        );
        f.ensure_private();
    }
}

#[test]
fn a_bad_opening_receipt_never_falls_back_to_timestamp_alignment() {
    let mut f = Fixture::new();
    paginated(&mut f, true);
    bind(&f, true);
    let rev = f.revision();
    f.recover();
    assert_eq!(
        f.speed()["reasons"],
        json!({"unverifiable_or_oversize_source":1})
    );
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts"),
        1
    );
    assert_eq!(f.revision(), rev);
}
