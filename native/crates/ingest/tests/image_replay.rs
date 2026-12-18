mod common;
use common::*;
use serde_json::{Value, json};
use std::{fs, path::PathBuf};
use usage_ingest::{CaptureLimits, capture_with_limits};

fn invoke(id: &str) -> Value {
    json!({"type":"response_item","timestamp":TIME,"payload":{
        "type":"function_call","name":"image_gen","call_id":id,
        "arguments":json!({"prompt":"PRIVATE","model":"gpt-image-2","quality":"high",
            "size":"1024x1024"}).to_string()}})
}

fn result(id: &str) -> Value {
    json!({"type":"response_item","timestamp":TIME,"payload":{
        "type":"function_call_output","call_id":id,
        "output":json!({"model":"gpt-image-2","usage":{"image_output_tokens":20,
            "text_input_tokens":10,"total_tokens":30},"data":[{"b64_json":"SECRET"},{}]}).to_string()}})
}

fn direct(id: &str) -> Value {
    json!({"type":"response_item","timestamp":TIME,"payload":{"type":"image_generation_call",
        "id":id,"model":"gpt-image-2","size":"1024x1024","quality":"high",
        "data":[{}],"usage":{"total_tokens":30,"image_output_tokens":20}}})
}

fn gap(f: &Fixture, rows: &[Value]) -> (PathBuf, Vec<u8>, PathBuf) {
    let (base, page) = f.corpus();
    let content = fs::read(&base).unwrap();
    fs::remove_file(&base).unwrap();
    append(&page, rows);
    let first = f.capture();
    assert_eq!(first["file_errors"], 0, "{first}");
    assert_eq!(f.totals(), [30]);
    assert_eq!(f.state()["history_gap_ordinal"], 5);
    (base, content, page)
}

fn batch(f: &Fixture) -> Value {
    let v = capture_with_limits(
        &mut f.open(),
        &f.home,
        false,
        CaptureLimits {
            batch_bytes: 2048,
            file_bytes: 520,
        },
        &[],
    )
    .unwrap();
    assert!(v["parse_bytes"].as_u64().unwrap() <= 2048);
    assert_eq!(v["file_errors"], 0, "{v}");
    v
}

fn current(f: &Fixture) -> i64 {
    f.scalar(
        "select generation_id from ledger_generations join ledger_sources using(source_id)
              where status='trusted' and source_key like 'codex-usage:page:%'",
    )
}

fn facts(f: &Fixture, generation: i64, id: &str) -> Value {
    f.open()
        .query_row(
            "select json_array(tool_call_id,timestamp,timestamp_us,task_id,root_task_id,usage_role,
            turn_id,project_id,kind,outcome,output_count,output_width,output_height,output_format,
            quality,model_family,model_variant,model_raw_identity,evidence_json,usage_json)
         from ledger_image_events where generation_id=? and tool_call_id=?",
            (generation, id),
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn gap_restore_resumes_with_prior_settlement_and_proved_pending_result() {
    let f = setup();
    let (base, content, page) = gap(&f, &[direct("done"), invoke("later"), invoke("waiting")]);
    let prior = current(&f);
    let done = facts(&f, prior, "done");
    let attempt = facts(&f, prior, "later");
    let waiting = facts(&f, prior, "waiting");
    assert_eq!(attempt[9], "attempted");
    append(&page, &[result("later"), direct("suffix"), token(180, 6)]);
    fs::write(base, content).unwrap();
    let mut stages = 0;
    for _ in 0..12 {
        let v = batch(&f);
        if v["rebuilt_files"] == 1 {
            break;
        }
        assert_eq!(v["staged_files"], 1, "{v}");
        stages += 1;
        assert_eq!(current(&f), prior);
        assert_eq!(facts(&f, prior, "done"), done);
        assert_eq!(facts(&f, prior, "later"), attempt);
        assert_eq!(f.state()["image_capture"].as_array().unwrap().len(), 2);
        assert_eq!(f.scalar::<i64>("select count(*) from image_operations"), 3);
        assert_eq!(
            f.scalar::<i64>(
                "select count(*) from schema_meta where key glob 'native-replay-v1:*'
            and (instr(value,'PRIVATE') or instr(value,'SECRET') or instr(value,'b64_json'))"
            ),
            0
        );
    }
    assert!(stages >= 3);
    let new = current(&f);
    assert_ne!(new, prior);
    assert_eq!(facts(&f, new, "done"), done);
    assert_eq!(facts(&f, prior, "done"), done);
    assert_eq!(facts(&f, new, "waiting"), waiting);
    assert_eq!(facts(&f, prior, "later"), attempt);
    let settled = facts(&f, new, "later");
    assert_eq!(settled[9], "succeeded");
    assert_eq!(settled[10], 2);
    assert_eq!(
        serde_json::from_str::<Value>(settled[19].as_str().unwrap()).unwrap()["total_tokens"],
        30
    );
    assert_eq!(f.scalar::<i64>("select count(*) from image_operations"), 4);
    assert_eq!(
        f.scalar::<i64>("select count(*) from schema_meta where key glob 'native-replay-v1:*'"),
        0
    );
    assert_eq!(f.totals().iter().sum::<i64>(), 180);
    assert!(f.state().get("history_gap_ordinal").is_none());
    assert_eq!(f.state()["image_capture"].as_array().unwrap().len(), 1);
    assert_eq!(f.state()["image_capture"][0]["tool_call_id"], "waiting");
    assert_eq!(f.capture()["source_bytes_read"], 0);
    append(&page, &[result("waiting")]);
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(current(&f), new);
    assert_eq!(facts(&f, new, "waiting")[9], "succeeded");
    assert_eq!(f.state()["image_capture"], json!([]));
}

#[test]
fn bounded_settlement_requires_structural_payload_identity() {
    for nested in [true, false] {
        let f = setup();
        let (base, content, page) = gap(&f, &[invoke("pending")]);
        let prior = current(&f);
        let output = json!({"data":[{"b64_json":"SECRET".repeat(1024)}]}).to_string();
        let payload = if nested {
            json!({"type":"function_call_output","metadata":{"id":"pending"},
                "call_id":"nonimage","output":output})
        } else {
            json!({"type":"function_call_output","call_id":"pending","output":output})
        };
        append(
            &page,
            &[json!({"type":"response_item","timestamp":TIME,"payload":payload})],
        );
        fs::write(base, content).unwrap();
        let v = f.capture();
        if nested {
            assert_eq!(v["file_errors"], 1, "{v}");
            assert_eq!(current(&f), prior);
            assert_eq!(f.state()["image_capture"][0]["tool_call_id"], "pending");
        } else {
            assert_eq!(v["rebuilt_files"], 1, "{v}");
            assert_eq!(facts(&f, current(&f), "pending")[9], "succeeded");
            assert_eq!(f.state()["image_capture"], json!([]));
        }
        assert_eq!(facts(&f, prior, "pending")[9], "attempted");
    }
}

#[test]
fn post_install_mismatch_rolls_back_and_preserves_staged_cursor() {
    let f = setup();
    let (base, content, page) = gap(&f, &[invoke("pending"), direct("trusted")]);
    let prior = current(&f);
    append(&page, &[result("pending")]);
    fs::write(base, content).unwrap();
    assert_eq!(batch(&f)["staged_files"], 1);
    let rev = f.revision();
    let old_checkpoint = f.state();
    let saved = || {
        f.scalar::<String>(
            "select group_concat(value,'|') from schema_meta where key glob 'native-replay-v1:*'",
        )
    };
    let before = saved();
    let mut db = f.open();
    db.execute_batch(
        "create temp trigger fake after insert on ledger_image_events
        when new.tool_call_id='pending' begin
        update ledger_image_events set output_count=99 where image_event_id=new.image_event_id;
        update image_operations set output_count=99 where tool_call_id='pending'; end",
    )
    .unwrap();
    let err = usage_ingest::capture(&mut db, &f.home, false).unwrap_err();
    assert!(
        err.to_string().contains("inconsistent stored generation"),
        "{err}"
    );
    drop(db);
    assert_eq!(f.revision(), rev);
    assert_eq!(current(&f), prior);
    assert_eq!(f.state(), old_checkpoint);
    assert_eq!(before, saved());
    assert_eq!(facts(&f, prior, "pending")[9], "attempted");
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_meta where key glob 'source-rebuild:*'"),
        0
    );
    assert_eq!(f.capture()["rebuilt_files"], 1);
    assert_eq!(facts(&f, current(&f), "pending")[10], 2);
}

#[test]
fn missing_or_disagreeing_cache_ledger_and_model_proofs_block_repair() {
    for sql in [
        "delete from image_operations",
        "delete from ledger_image_events",
        "update ledger_image_events set root_task_id='alt'",
        "update image_operations set output_count=42",
        "update ledger_image_events set model_family='unknown'",
        "update ledger_image_events set timestamp_us=0; update image_operations set timestamp_us=0",
        "update ledger_image_events set usage_json='{}'; update image_operations set usage_json='{}'",
    ] {
        let f = setup();
        let (base, content, _) = gap(&f, &[direct("trusted")]);
        let prior = current(&f);
        f.open().execute_batch(sql).unwrap();
        fs::write(base, content).unwrap();
        let v = f.capture();
        assert_eq!(v["rebuilt_files"], 0, "{sql}: {v}");
        assert_eq!(v["file_errors"], 1, "{sql}: {v}");
        assert_eq!(current(&f), prior);
        assert_eq!(f.state()["history_gap_ordinal"], 5);
        assert_eq!(
            f.scalar::<i64>("select count(*) from ledger_generations where status='superseded'"),
            0
        );
    }
}

#[test]
fn ordinary_semantic_repair_replays_exact_image_instead_of_copying_by_key() {
    let f = setup();
    let path = f.file("task.jsonl");
    append(&path, &[meta("task"), token(100, 1), direct("done")]);
    f.capture();
    let old = f.scalar::<i64>("select generation_id from ledger_generations");
    let new = f.file("task.tmp");
    append(
        &new,
        &[meta("task"), token(110, 1), direct("done"), token(150, 2)],
    );
    fs::rename(&new, &path).unwrap();
    assert_eq!(f.capture()["file_errors"], 1);
    assert_eq!(f.capture()["rebuilt_files"], 1);
    assert_eq!(f.totals(), [110, 40]);
    let active =
        f.scalar::<i64>("select generation_id from ledger_generations where status='trusted'");
    assert_ne!(active, old);
    assert_eq!(facts(&f, old, "done"), facts(&f, active, "done"));
    assert_eq!(f.scalar::<i64>("select count(*) from image_operations"), 1);
}

#[test]
fn conflicting_semantic_rewrites_never_supersede_or_import_by_id() {
    let mut changed_usage = direct("trusted");
    changed_usage["payload"]["usage"]["total_tokens"] = json!(31);
    let mut changed_count = direct("trusted");
    changed_count["payload"]["data"] = json!([{}, {}]);
    let mut changed_model = direct("trusted");
    changed_model["payload"]["model"] = json!("gpt-image-2.5");
    let mut changed_call = invoke("trusted");
    changed_call["payload"]["arguments"] =
        json!(json!({"model":"gpt-image-2","quality":"low"}).to_string());
    let mut failed = direct("trusted");
    failed["payload"]["status"] = json!("failed");
    let mut lookalike = invoke("trusted");
    lookalike["payload"]["arguments"] = json!(
        lookalike["payload"]["arguments"]
            .as_str()
            .unwrap()
            .replace("PRIVATE", "CHANGED")
    );
    for (case, before, replacement) in [
        ("missing", direct("trusted"), vec![direct("other")]),
        ("count", direct("trusted"), vec![changed_count]),
        ("usage", direct("trusted"), vec![changed_usage]),
        ("failure", direct("trusted"), vec![failed]),
        ("model", direct("trusted"), vec![changed_model]),
        (
            "owner",
            direct("trusted"),
            vec![turn("other", "gpt-6.2-sol", 7), direct("trusted")],
        ),
        ("unsettle", direct("trusted"), vec![invoke("trusted")]),
        (
            "direct instead of result",
            invoke("trusted"),
            vec![direct("trusted")],
        ),
        (
            "modified invocation",
            invoke("trusted"),
            vec![changed_call, result("trusted")],
        ),
        (
            "changed prompt",
            invoke("trusted"),
            vec![lookalike, result("trusted")],
        ),
        (
            "duplicate",
            invoke("trusted"),
            vec![invoke("trusted"), invoke("trusted"), result("trusted")],
        ),
        (
            "different turn result",
            invoke("trusted"),
            vec![
                invoke("trusted"),
                turn("other", "gpt-6.2-sol", 7),
                result("trusted"),
            ],
        ),
    ] {
        let f = setup();
        let (base, content, page) = gap(&f, &[before]);
        let prior = current(&f);
        let original = facts(&f, prior, "trusted");
        let pending = f.state()["image_capture"].clone();
        let saved = fs::read_to_string(&page).unwrap();
        let prefix = saved.trim_end().rsplit_once('\n').unwrap().0;
        fs::write(&page, format!("{prefix}\n")).unwrap();
        append(&page, &replacement);
        append(
            &page,
            &[json!({"type":"compacted","payload":{"ignored":"X".repeat(450)}})],
        );
        fs::write(base, content).unwrap();
        let first = f.capture();
        assert_eq!(first["file_errors"], 1, "{case}: {first}");
        let retry = f.capture();
        assert_eq!(retry["file_errors"], 1, "{case}: {retry}");
        assert!(
            f.scalar::<String>("select error from files where file_key like 'codex-usage:page:%'")
                .contains("image accounting"),
            "{case}: {retry}"
        );
        assert_eq!(current(&f), prior, "{case}");
        assert_eq!(facts(&f, prior, "trusted"), original, "{case}");
        assert_eq!(f.state()["image_capture"], pending, "{case}");
        assert_eq!(
            f.scalar::<i64>("select count(*) from ledger_meta where key glob 'source-rebuild:*'"),
            0
        );
        assert_eq!(f.scalar::<i64>("select count(*) from image_operations"), 1);
    }
}
