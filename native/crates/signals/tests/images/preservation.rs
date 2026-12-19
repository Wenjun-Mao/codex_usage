use super::*;
use std::{io::Write, path::Path};

fn long_result(path: &Path, escaped: bool, split: bool) {
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    if split {
        // Put 6 KiB of the result in the first backfill slice. Ingest
        // instead admits this exact row as a unit on its next capture.
        let padding = (16 << 20) - 6144 - file.metadata().unwrap().len() as usize;
        let head = r#"{"type":"event_msg","payload":{"type":"user_message","message":""#;
        let end = "\"}}\n";
        write!(
            file,
            "{head}{}{end}",
            "x".repeat(padding - head.len() - end.len())
        )
        .unwrap();
    }
    // A noncanonical key order takes the exact language path. The count
    // and usage are deliberately beyond the timing reader's header.
    let row = json!({"timestamp":"2026-09-12T10:00:03Z","type":"response_item",
        "payload":{"call_id":"image","type":"function_call_output","output":{
            "note":format!("\u{4e2d}{}","PRIVATE".repeat(1500)),
            "model":"gpt-image-2","data":[{},{}],
            "usage":{"text_input_tokens":10,"image_output_tokens":20,"total_tokens":30}}}});
    let raw = row.to_string();
    let raw = if escaped {
        raw.replace('\u{4e2d}', r#"\u4e2d"#)
    } else {
        raw
    };
    writeln!(file, "{raw}").unwrap();
}

fn accounting(f: &Fixture) -> Vec<(String, i64, String, String)> {
    ["image_operations", "ledger_image_events"]
        .iter()
        .map(|table| {
            assert_eq!(f.scalar::<i64>(&format!("SELECT count(*) FROM {table}")), 1);
            f.db.query_row(
                &format!(
                    "SELECT outcome,output_count,usage_json,evidence_json
            FROM {table} WHERE tool_call_id='image'"
                ),
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap()
        })
        .collect()
}

#[test]
fn exact_unicode_results_survive_artifact_backfill_and_restart() {
    for (escaped, split) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut f = Fixture::new();
        let path = f.source(TASK);
        append(
            &path,
            &[tool(
                "image",
                json!({"model":"gpt-image-2","prompt":"PRIVATE"}),
            )],
        );
        long_result(&path, escaped, split);
        f.language();
        if split {
            f.language();
        }
        let prior = accounting(&f);
        for (outcome, count, usage, _) in &prior {
            assert_eq!(outcome, "succeeded");
            assert_eq!(*count, 2);
            assert_eq!(
                serde_json::from_str::<Value>(usage).unwrap()["total_tokens"],
                30
            );
        }
        artifact(&f, TASK, true);
        f.reopen();
        for table in ["image_operations", "ledger_image_events"] {
            f.db.execute_batch(&format!("CREATE TEMP TRIGGER guard_{table} BEFORE INSERT ON {table}
                WHEN NEW.outcome!='succeeded' OR NEW.output_count!=2 OR json_extract(NEW.usage_json,'$.total_tokens') IS NOT 30
                BEGIN SELECT RAISE(ABORT,'settled image downgrade'); END")).unwrap();
        }
        f.recover();
        assert_eq!(f.images()["complete"], true);
        assert_eq!(accounting(&f), prior);
        f.reopen();
        f.recover();
        assert_eq!(accounting(&f), prior);
        // A write guard alone is insufficient: exact recovery must also
        // reconstruct a missing operation, without persisting the body.
        f.db.execute_batch(
            "DELETE FROM ledger_image_events; DELETE FROM image_operations;
            DELETE FROM ledger_meta WHERE key='image_backfill_state_v1'",
        )
        .unwrap();
        f.recover();
        assert_eq!(accounting(&f), prior);
        f.ensure_private();
    }
}
