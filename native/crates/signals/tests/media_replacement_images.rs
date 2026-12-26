mod common;

use common::*;
use serde_json::{Value, json};
use std::{fs, io::Write};
use usage_signals::ImageBatch;

const ART: &str = "exec-07b936fd-4c91-4430-b953-677e7abaafe7";

fn nested(args: &str) -> Value {
    item(
        json!({"type":"custom_tool_call","name":"exec","call_id":"nested",
        "input":format!("await tools.image_gen__imagegen({args});")}),
    )
}

fn capture_pair(
    f: &mut Fixture,
    [invocation, completion]: [Value; 2],
    split: bool,
    kind: &str,
    outcome: &str,
    count: u64,
) -> (u64, u64) {
    let path = f.source("task");
    let id = invocation["payload"]["call_id"].as_str().unwrap();
    if !split {
        append(&path, &[response(0).remove(0)]);
    }
    append(&path, std::slice::from_ref(&invocation));
    let read = |f: &mut Fixture| {
        let stats = usage_ingest::capture(&mut f.db, &f.home, false).unwrap();
        stats["source_bytes_read"].as_u64().unwrap()
    };
    let mut bytes = 0;
    if split {
        bytes += read(f);
        assert_eq!(events(f), json!([[id, "attempted", 0]]));
        let queue = pending(f);
        assert_eq!(queue.as_array().unwrap().len(), 1);
        assert_eq!(queue[0]["tool_call_id"], id);
        assert_eq!(queue[0]["kind"], kind);
        f.reopen();
    }
    append(&path, std::slice::from_ref(&completion));
    bytes += read(f);
    let size = path.metadata().unwrap().len();
    assert_eq!(events(f), json!([[id, outcome, count]]));
    assert_eq!(
        f.scalar::<String>("SELECT kind FROM ledger_image_events"),
        kind
    );
    assert_eq!(pending(f), json!([]));
    assert_eq!(
        f.scalar::<i64>("SELECT byte_offset FROM parser_checkpoints"),
        size as i64
    );

    // The ledger collapses a call to its last value. Check the production
    // batch before publication too, using the same fixed session and turn.
    if !split {
        let state = f.scalar::<Value>("SELECT state_json FROM parser_checkpoints");
        let mut batch = ImageBatch::default();
        let observe = |batch: &mut ImageBatch, row: &Value| {
            let raw = serde_json::to_vec(row).unwrap();
            batch.observe(&f.home, row, &raw, &state).unwrap();
        };
        observe(&mut batch, &invocation);
        assert_eq!(last_step(&batch, 1), json!([id, "Invoke", "attempted", 0]));
        let attempts = batch.pending().unwrap();
        assert_eq!(attempts.len(), 1);
        assert_eq!(attempts[0]["kind"], kind);
        assert_eq!(attempts[0]["outcome"], "attempted");
        assert_eq!(attempts[0]["output_count"], 0);
        observe(&mut batch, &completion);
        assert!(batch.pending().unwrap().is_empty());
        assert_eq!(last_step(&batch, 2), json!([id, "Settle", outcome, count]));
    }
    (bytes, size)
}

// Inspect the step immediately after each row, before another write to the
// same call can replace the operation in the keyed changes map.
fn last_step(batch: &ImageBatch, expected_len: usize) -> Value {
    let batch = json!(batch);
    let steps = batch["steps"].as_array().unwrap();
    assert_eq!(steps.len(), expected_len);
    let step = steps.last().unwrap();
    let id = step["call"].as_str().unwrap();
    let op = &batch["changes"][id];
    json!([id, step["phase"], op["outcome"], op["output_count"]])
}

#[test]
fn nested_reference_uses_signed_family_and_dimensions_without_inventing_variant() {
    for (version, family) in [("2.0", "gpt-image-2"), ("2.5", "gpt-image-2.5")] {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(1536u32.to_be_bytes());
        png.extend(1024u32.to_be_bytes());
        png.extend([8, 6, 0, 0, 0]);
        png.extend(
            format!(
                "c2pa.actions.v2 c2pa.signature softwareAgent name gpt-image version {version}"
            )
            .bytes(),
        );
        let rows = [
            nested("{prompt:'PRIVATE',referenced_image_paths:['/private/input.png']}"),
            item(
                json!({"type":"custom_tool_call_output","call_id":"nested","output":[
                    {"type":"input_text","text":format!("output_hint: {ART}.png")},
                    {"type":"input_text","text":"image_url: data:image/png;base64,PRIVATE"}
                ]}),
            ),
        ];
        for split in [true, false] {
            let mut f = Fixture::new();
            let dir = f.home.join("generated_images/task");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(format!("{ART}.png")), &png).unwrap();
            capture_pair(
                &mut f,
                rows.clone(),
                split,
                "edit_reference",
                "succeeded",
                1,
            );
            assert_eq!(f.scalar::<Value>("SELECT json_array(output_width,output_height,model_family,model_variant,json(evidence_json)) FROM ledger_image_events"),
                json!([1536,1024,family,"unknown",[{"source":"signed_c2pa","raw_identity":"gpt-image","confidence":"high","version":version}]]));
        }
    }
}

#[test]
fn quoted_json_reference_is_an_edit_and_extension_settles_without_saved_path() {
    let quoted =
        json!(json!({"prompt":"PRIVATE","num_last_images_to_include":1}).to_string()).to_string();
    for (args, kind) in [
        (quoted.as_str(), "edit_reference"),
        ("{prompt:'PRIVATE'}", "generate"),
    ] {
        let extension = json!({"type":"event_msg","timestamp":"2026-10-08T12:00:03Z",
            "payload":{"type":"item_completed","item":{"type":"Extension","kind":"image_gen.generation",
                "id":ART,"status":"completed","failure":null,"savedPath":"/PRIVATE/never-persist.png"}}});
        for split in [true, false] {
            let mut f = Fixture::new();
            capture_pair(
                &mut f,
                [nested(args), extension.clone()],
                split,
                kind,
                "succeeded",
                1,
            );
            assert!(
                !f.scalar::<String>("SELECT state_json FROM parser_checkpoints")
                    .contains("never-persist")
            );
        }
    }
}

#[test]
fn model_snapshots_normalize_case_family_and_named_variant() {
    let mut f = Fixture::new();
    let path = f.source("task");
    for (id, model) in [
        ("a", "gpt-image-2-2026-04-21"),
        ("b", "GPT-IMAGE-2.5-SUNBURST-2026-09-08"),
        ("c", "gpt-image-2.5-flare"),
    ] {
        append(&path, &[call(id, json!({"model":model}))]);
    }
    f.language();
    assert_eq!(f.scalar::<Value>("SELECT json_group_array(json_array(model_family,model_variant) ORDER BY tool_call_id) FROM ledger_image_events"),
        json!([["gpt-image-2","unknown"],["gpt-image-2.5","sunburst"],["gpt-image-2.5","flare"]]));
}

fn item(payload: Value) -> Value {
    json!({"type":"response_item","timestamp":"2026-10-08T12:00:02Z","payload":payload})
}

fn call(id: &str, args: Value) -> Value {
    item(
        json!({"type":"function_call","name":"image_gen","call_id":id,"arguments":args.to_string()}),
    )
}

fn edit(id: &str) -> Value {
    call(
        id,
        json!({"model":"gpt-image-2","prompt":"PRIVATE","size":"1024x1024",
        "quality":"high","referenced_image_paths":["/private/input.png"]}),
    )
}

fn result(id: &str, output: Value) -> Value {
    item(json!({"type":"function_call_output","call_id":id,"output":output}))
}

fn success(id: &str, n: usize) -> Value {
    result(
        id,
        json!({"model":"gpt-image-2","data":vec![json!({});n],"usage":{
            "text_input_tokens":10,"cached_text_input_tokens":0,"image_input_tokens":0,
            "cached_image_input_tokens":0,"image_output_tokens":20,"total_tokens":30
        }})
        .to_string()
        .into(),
    )
}

fn pending(f: &Fixture) -> Value {
    f.ensure_private();
    let state = f.scalar::<String>("SELECT state_json FROM parser_checkpoints");
    assert!(
        !state.contains("PRIVATE") && !state.contains("input.png") && !state.contains("base64")
    );
    assert!(state.len() < 12_000);
    serde_json::from_str::<Value>(&state).unwrap()["image_capture"].clone()
}

fn events(f: &Fixture) -> Value {
    f.scalar("SELECT json_group_array(json_array(tool_call_id,outcome,output_count) ORDER BY tool_call_id)
        FROM ledger_image_events")
}

#[test]
fn split_result_waits_for_delimiter_then_settles_original_edit_alongside_direct_event() {
    for direct in [None, Some("direct-1"), Some("a-direct")] {
        let mut f = Fixture::new();
        let path = f.source("task");
        append(&path, &[response(0).remove(0), edit("call-1")]);
        let start = path.metadata().unwrap().len();
        let raw = format!("{}\n", success("call-1", 2));
        let split = if direct.is_some() { raw.len() / 2 } else { 0 };
        let write = |bytes: &[u8]| {
            fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap()
                .write_all(bytes)
                .unwrap()
        };
        write(&raw.as_bytes()[..split]);
        f.language();
        assert_eq!(
            f.scalar::<i64>("SELECT byte_offset FROM parser_checkpoints"),
            start as i64
        );
        let queue = pending(&f);
        assert_eq!(queue.as_array().unwrap().len(), 1);
        assert_eq!(queue[0]["tool_call_id"], "call-1");
        assert_eq!(queue[0]["kind"], "edit_reference");
        assert_eq!(events(&f), json!([["call-1", "attempted", 0]]));
        let id = f.scalar::<i64>("SELECT image_event_id FROM ledger_image_events");
        f.reopen();
        write(&raw.as_bytes()[split..]);
        if let Some(direct) = direct {
            append(
                &path,
                &[item(json!({"type":"image_generation","id":direct,
                "model":"gpt-image-2","data":[{},{},{}]}))],
            );
            // Replay the actual suffix from the committed delimiter. The second
            // ID variant sorts before the call, unlike the order in the stream.
            let state = f.scalar::<Value>("SELECT state_json FROM parser_checkpoints");
            let mut batch = ImageBatch::new(state["image_capture"].as_array().unwrap()).unwrap();
            let bytes = fs::read(&path).unwrap();
            let mut trace = Vec::new();
            for raw in bytes[start as usize..].split_inclusive(|b| *b == b'\n') {
                let row = serde_json::from_slice(raw).unwrap();
                batch.observe(&f.home, &row, raw, &state).unwrap();
                trace.push(last_step(&batch, trace.len() + 1));
            }
            assert_eq!(
                trace,
                [
                    json!(["call-1", "Settle", "succeeded", 2]),
                    json!([direct, "Direct", "succeeded", 3]),
                ]
            );
        }
        f.language();
        let mut expected = vec![json!(["call-1", "succeeded", 2])];
        if let Some(direct) = direct {
            expected.push(json!([direct, "succeeded", 3]));
            expected.sort_by(|a, b| a[0].as_str().cmp(&b[0].as_str()));
        }
        assert_eq!(events(&f), Value::Array(expected));
        assert_eq!(pending(&f), json!([]));
        assert_eq!(f.scalar::<i64>("SELECT image_event_id FROM ledger_image_events WHERE tool_call_id='call-1'
            AND json_extract(usage_json,'$.cached_text_input_tokens')=0 AND json_extract(usage_json,'$.image_input_tokens')=0"), id);
    }
}

#[test]
fn explicit_zero_beats_requested_count_and_large_escaped_error_settles_failure() {
    let zero = result("a", json!({"output_count":0,"n":2,"status":"succeeded"}));
    let error = result(
        "b",
        json!({"error":"generation failed","detail":"a".repeat(2_000_000)})
            .to_string()
            .into(),
    );
    for (id, row, outcome) in [("a", &zero, "succeeded"), ("b", &error, "failed")] {
        capture_pair(
            &mut Fixture::new(),
            [edit(id), row.clone()],
            false,
            "edit_reference",
            outcome,
            0,
        );
    }

    let mut f = Fixture::new();
    let path = f.source("task");
    append(&path, &[edit("a"), edit("b")]);
    f.language();
    assert_eq!(
        events(&f),
        json!([["a", "attempted", 0], ["b", "attempted", 0]])
    );
    append(&path, &[zero, error]);
    f.language();
    assert_eq!(
        events(&f),
        json!([["a", "succeeded", 0], ["b", "failed", 0]])
    );
    assert_eq!(pending(&f), json!([]));
}

#[test]
fn large_input_and_result_are_drained_with_bounded_reads_and_private_checkpoints() {
    let body = "a".repeat(2_000_000);
    let rows = [
        call(
            "large",
            json!({"model":"gpt-image-2","prompt":"PRIVATE","input_image":body}),
        ),
        result(
            "large",
            json!({"data":[{"b64_json":body}]}).to_string().into(),
        ),
    ];
    // The bounded prefix proves success, not the length of the data array.
    for split in [true, false] {
        let (bytes, size) = capture_pair(
            &mut Fixture::new(),
            rows.clone(),
            split,
            "generate",
            "succeeded",
            0,
        );
        assert!(size > 4_000_000);
        assert!(bytes < 2 * size, "{bytes} bytes read for {size} bytes");
    }
}

#[test]
fn explicit_nulls_and_absent_references_are_generated_not_edits() {
    let mut f = Fixture::new();
    let path = f.source("task");
    for i in 0..10 {
        let args = match i {
            0..=1 => json!({}),
            2..=5 => json!({"referenced_image_paths":null,"num_last_images_to_include":null}),
            6..=7 => json!({"num_last_images_to_include":1}),
            _ => json!({"referenced_image_paths":[true]}),
        };
        append(&path, &[call(&i.to_string(), args)]);
    }
    f.language();
    assert_eq!(
        f.scalar::<Value>(
            "SELECT json_group_array(kind ORDER BY tool_call_id) FROM ledger_image_events"
        ),
        json!([
            "generate",
            "generate",
            "generate",
            "generate",
            "generate",
            "generate",
            "edit_reference",
            "edit_reference",
            "edit_reference",
            "edit_reference"
        ])
    );
}
