mod common;
use common::*;
use serde_json::json;
use sha2::{Digest, Sha256};

#[test]
fn adopt_python_pending_response_without_rereading_history() {
    let mut f = Fixture::new();
    let path = f.source("task");
    append(&path, &response(0));
    append(&path, &response(1)[..5]);
    f.capture();
    // Python parser_state_to_json, observed_speed_fixture.write_source(count=1)
    // followed by response(1)[:5]. Keep the native test's actual file guards.
    let speed = r#"{"items":[["turn-1",1791460830000.0,1791460831000.0,"Reasoning","reason-1"],
      ["turn-1",1791460831000.0,1791460832000.0,"AgentMessage","answer-1"]],
      "last_at":1791460832000.0,"model":"gpt-6.1-sol","output_end":1791460832000.0,
      "output_start":1791460832000.0,"pending":{"at":1791460832000.0,"id":"response-1",
      "model":"","turn":"turn-1","usage":[100,20,5,600,200,700]},"safe":true,"turn":"turn-1","version":1}"#;
    f.db.execute_batch(
        "DELETE FROM ledger_meta WHERE key LIKE 'native-signals%';
        DELETE FROM schema_meta WHERE key LIKE 'native-language-v1:%'",
    )
    .unwrap();
    f.db.execute(
        "UPDATE parser_checkpoints SET state_json=json_set(state_json,'$.speed_state',json(?))",
        [speed],
    )
    .unwrap();
    let before = f.speed();
    assert_eq!(f.recover()["source_opens"], 0);
    assert_eq!(f.speed(), before);
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_meta WHERE key LIKE 'native-signals-v1:%'"),
        1
    );
    f.reopen();
    append(&path, &response(1)[5..]);
    let stats = f.capture();
    assert_eq!(stats["sources"], 1);
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts WHERE reason=''"),
        2
    );
    f.ensure_private();
}

// SHA-256s of reference rows from observed_speed_fixture.response(i,
// response_id=f"result-{i}-\u00fc\U0001f33f", seconds=2+i%3), after the
// mutations below, refresh_cached_session_data and synchronize_parser_workset.
// Include the literal JSON encoding: duplicate settlement compares its hash.
#[test]
fn differential_thirty_python_responses() {
    let mut f = Fixture::new();
    let path = f.source("task");
    for i in 0..30 {
        let mut v = response(i);
        v[4]["payload"]["response_id"] = json!(format!("result-{i}-\u{fc}\u{1f33f}"));
        let start = AT + 30_000 * i;
        let duration = (2 + i % 3) * 1000;
        let mid = start + duration / 2;
        v[1]["payload"]["completed_at_ms"] = json!(mid);
        v[2]["payload"]["started_at_ms"] = json!(mid);
        v[2]["payload"]["completed_at_ms"] = json!(start + duration);
        for (r, n) in [
            (1, duration / 2),
            (2, duration),
            (3, duration),
            (4, duration),
            (5, duration + 1),
        ] {
            v[r]["timestamp"] = json!(
                chrono::DateTime::from_timestamp_millis(start + n)
                    .unwrap()
                    .to_rfc3339()
            );
        }
        match i % 5 {
            1 => v[2]["payload"]["started_at_ms"] = json!(mid as f64 + 0.25),
            2 => v[1]["payload"]["completed_at_ms"] = json!(mid as f64 - 0.123),
            3 => {
                v[3]["payload"]["internal_chat_message_metadata_passthrough"] =
                    json!({"turn_id":"bad"})
            }
            4 => {
                v.remove(4);
            }
            _ => {}
        }
        append(&path, &v);
        if i == 14 {
            f.capture();
            f.reopen();
        }
    }
    f.capture();
    for (table, columns, reference) in [
        (
            "speed_cache_facts",
            "evidence_json",
            "fa74f8af9a424950e2050fde869f90a9a61a55a4248a00c566db9c0c22b464d1",
        ),
        (
            "ledger_speed_facts",
            "evidence_json||'|'||signature",
            "73e78ac7fe4b6bcc2cdbf25d30524d252963e54e40d3a170c83eb1de0033340c",
        ),
    ] {
        let rows =
            f.db.prepare(&format!(
                "SELECT {columns} FROM {table} ORDER BY record_index"
            ))
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(rows.len(), 30);
        assert_eq!(
            hex::encode(Sha256::digest(rows.join("\n"))),
            reference,
            "{table}"
        );
    }
}
