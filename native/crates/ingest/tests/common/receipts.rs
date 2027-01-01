//! Paired wrapper and independent item receipts from a pre-replay ledger.
use super::common::*;
use serde_json::{Value, json};

pub(super) fn wrapper(id: &str) -> Value {
    json!({"type":"response_item","timestamp":TIME,"payload":{
        "type":"custom_tool_call","name":"exec","call_id":id,
        "input":"await Promise.all(batch.map(async spec => await tools.image_gen__imagegen({prompt:spec})))"}})
}

pub(super) fn returned(id: &str) -> Value {
    json!({"type":"response_item","timestamp":TIME,"payload":{
        "type":"custom_tool_call_output","call_id":id,"output":"script running"}})
}

pub(super) fn item_id(n: u32) -> String {
    format!("exec-abcdef01-1234-4567-89ab-{n:012}")
}

pub(super) fn done(n: u32) -> Value {
    json!({"type":"event_msg","timestamp":TIME,"payload":{"type":"item_completed",
        "thread_id":THREAD,"turn_id":"turn","item":{"type":"Extension","kind":"image_gen.generation",
        "status":"completed","failure":null,"id":item_id(n),"generationId":format!("abcd1234-1234-4321-9876-{n:012}"),
        "savedPath":"PRIVATE","result":"SECRET","revisedPrompt":"SECRET",
        "inputImages":[{"path":"PRIVATE","sha256":"SECRET"}]}}})
}

pub(super) fn count(f: &Fixture) -> Value {
    f.scalar(&format!(
        "select json_array(count(*),sum(output_count),sum(outcome='failed'),
              sum(json_extract(usage_json,'$.reference_count'))) from ({})",
        usage_ledger::TRUSTED_IMAGES
    ))
}

pub(super) fn backfill_receipt(f: &Fixture, row: Value) {
    let mut batch = usage_signals::ImageBatch::default();
    batch
        .observe(
            &f.home,
            &row,
            &serde_json::to_vec(&row).unwrap(),
            &f.state(),
        )
        .unwrap();
    let mut db = f.open();
    let tx = db.transaction().unwrap();
    let (key, generation, size): (String, i64, i64) = tx
        .query_row(
            "select source_key,generation_id,captured_size from ledger_sources
         join ledger_generations using(source_id) where status='trusted'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    let prior =
        usage_signals::verified_prefix(&tx, &key, generation, size.try_into().unwrap()).unwrap();
    batch.publish(&tx, &key, generation, Some(prior)).unwrap();
    tx.commit().unwrap();
}
