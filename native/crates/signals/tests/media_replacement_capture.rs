mod common;

use chrono::{DateTime, Duration};
use common::*;
use serde_json::{Value, json};
use std::fs;

fn usage_record(f: &Fixture) -> Value {
    // Check both persisted projections. The fixture root differs between runs;
    // verify the exact path locally before comparing the stable source key.
    let path = f.home.join("sessions").join("rollout-task.jsonl");
    assert_eq!(f.scalar::<i64>("SELECT count(*) FROM usage_records"), 1);
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_usage_events"),
        1
    );
    let raw = f.scalar::<Value>(
        "SELECT json_array(file_key,record_index,timestamp,timestamp_us,session_id,turn_id,
            model,effort,collaboration_mode,project_key,project_label,json(project_aliases_json),
            cwd,git_repository_url,git_branch,parent_thread_id,usage_role,input_tokens,
            cached_input_tokens,cache_write_input_tokens,output_tokens,reasoning_output_tokens,
            total_tokens) FROM usage_records",
    );
    let event = f.scalar::<Value>(
        "SELECT json_array(s.source_key,e.source_record_index,e.timestamp,e.timestamp_us,
            e.task_id,e.turn_id,m.model_key,c.effort,c.collaboration_mode,p.project_key,p.label,
            json(c.project_aliases_json),c.cwd,c.repository_url,c.git_branch,e.parent_task_id,
            e.usage_role,e.input_tokens,e.cached_input_tokens,e.cache_write_input_tokens,
            e.output_tokens,e.reasoning_output_tokens,e.total_tokens)
         FROM ledger_usage_events e JOIN ledger_models m USING(model_id)
         JOIN ledger_contexts c USING(context_id) JOIN ledger_projects p USING(project_id)
         JOIN ledger_generations g USING(generation_id) JOIN ledger_sources s USING(source_id)
         JOIN usage_records u ON u.file_key=s.source_key AND u.record_index=e.source_record_index
         WHERE g.status='trusted' AND s.path=u.file_path AND p.repository_url=c.repository_url
           AND p.aliases_json=c.project_aliases_json",
    );
    assert_eq!(
        f.scalar::<String>("SELECT file_path FROM usage_records"),
        path.to_str().unwrap()
    );
    assert_eq!(raw, event);
    assert_eq!(
        event,
        json!([
            "task",
            0,
            "2026-10-08T12:00:02.001000+00:00",
            1791460802001000_i64,
            "task",
            "turn-0",
            "gpt-6.1-sol",
            "medium",
            "",
            "/synthetic/project",
            "project",
            [],
            "/synthetic/project",
            "",
            "",
            "",
            "root",
            100,
            20,
            5,
            600,
            200,
            700
        ])
    );
    event
}

fn single_fact(f: &Fixture, reason: &str) -> Value {
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts"),
        1
    );
    assert_eq!(f.reason(), reason);
    f.scalar(
        "SELECT json_array(record_index,response_id,timestamp_us,evidence_json,signature,reason)
         FROM ledger_speed_facts",
    )
}

#[test]
fn each_append_boundary_reproduces_full_usage_and_timing_evidence() {
    let rows = response(0);
    let inspect = |split| {
        let mut f = Fixture::new();
        let path = f.source("task");
        append(&path, &rows[..split]);
        if split != rows.len() {
            f.capture();
            f.ensure_private();
            f.reopen();
            append(&path, &rows[split..]);
        }
        f.capture();
        f.ensure_private();
        assert!(
            !f.scalar::<String>("SELECT state_json FROM parser_checkpoints")
                .contains("SECRET")
        );
        (usage_record(&f), single_fact(&f, ""))
    };
    let full = inspect(rows.len());
    for split in 0..rows.len() {
        assert_eq!(
            inspect(split),
            full,
            "after header plus {split} response rows"
        );
    }
}

fn shifted(index: i64, days: i64, seconds: i64) -> Vec<Value> {
    let mut rows = response(index);
    let offset = Duration::days(days);
    let base = AT + index * 30_000 + offset.num_milliseconds();
    for (i, row) in rows.iter_mut().enumerate() {
        let at = DateTime::parse_from_rfc3339(row["timestamp"].as_str().unwrap()).unwrap();
        let extra_ms = [0, 500, 1000, 1000, 1000, 1000][i] * (seconds - 2);
        row["timestamp"] = json!((at + offset + Duration::milliseconds(extra_ms)).to_rfc3339());
    }
    for i in [1, 2] {
        let mid = base + seconds * 500 * i as i64;
        rows[i]["payload"]["started_at_ms"] = json!(mid - seconds * 500);
        rows[i]["payload"]["completed_at_ms"] = json!(mid);
    }
    rows
}

fn five(f: &Fixture, task: &str, seconds: i64) -> std::path::PathBuf {
    let path = f.source(task);
    for i in 0..5 {
        append(&path, &shifted(i, 0, seconds));
    }
    path
}

fn accepted(f: &Fixture) -> i64 {
    f.scalar("SELECT count(*) FROM ledger_speed_facts WHERE reason=''")
}

fn tool(kind: &str, turn: &str) -> Value {
    json!({"type":"event_msg","timestamp":"2026-10-09T12:00:00Z",
        "payload":{"type":"item_completed","turn_id":turn,"item":{"type":kind,"id":"late"}}})
}

#[test]
fn late_timed_tools_and_outputs_revoke_only_the_overlapping_response() {
    for kind in [
        "Extension",
        "UnknownFutureItem",
        "ToolCall",
        "function_call_output",
    ] {
        let mut f = Fixture::new();
        let path = five(&f, "task", 2);
        f.capture();
        assert_eq!(accepted(&f), 5);
        let before = f.speed()["revision"].as_i64().unwrap();
        let mut row = tool(kind, "turn-0");
        row["payload"]["started_at_ms"] = json!(AT + if kind == "ToolCall" { 500 } else { 100 });
        row["payload"]["completed_at_ms"] = json!(AT + 1000);
        if kind == "function_call_output" {
            row = json!({"type":"response_item","timestamp":"2026-10-08T12:00:01Z",
                "payload":{"type":kind,"output":"PRIVATE TOOL CONTENT"}});
        }
        f.reopen();
        append(&path, &[row]);
        f.capture();
        assert_eq!(accepted(&f), 4, "{kind}");
        assert_eq!(f.reason(), "tool_execution_overlap");
        assert!(f.speed()["revision"].as_i64().unwrap() > before);
        f.ensure_private();
    }
}

#[test]
fn late_untimed_items_are_scoped_to_the_affected_turn_across_restart() {
    for (turn, kinds) in [
        (
            "unrelated-turn",
            [
                "Plan",
                "UserMessage",
                "SubAgentActivity",
                "Extension",
                "UnknownFutureItem",
            ],
        ),
        (
            "turn-0",
            [
                "CommandExecution",
                "DynamicToolCall",
                "CollabAgentToolCall",
                "McpToolCall",
                "Extension",
            ],
        ),
    ] {
        for kind in kinds {
            let mut f = Fixture::new();
            let path = five(&f, "task", 2);
            f.capture();
            assert_eq!(accepted(&f), 5);
            append(&path, &[tool(kind, turn)]);
            append(&path, &shifted(5, 2, 2));
            f.reopen();
            f.capture();
            assert_eq!(
                f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts"),
                6
            );
            assert_eq!(
                f.scalar::<i64>("SELECT count(*) FROM speed_cache_tools WHERE start_ms=-1"),
                0
            );
            if turn == "turn-0" {
                assert_eq!(accepted(&f), 5, "{kind}");
                assert_eq!(f.reason(), "missing_tool_interval");
                assert_eq!(
                    f.scalar::<Value>(
                        "SELECT json_group_array(turn_id) FROM speed_cache_uncertain_tools"
                    ),
                    json!([turn])
                );
            } else {
                assert_eq!(accepted(&f), 6, "{kind}");
            }
        }
    }
}

#[test]
fn missing_source_preserves_five_durable_samples() {
    let mut f = Fixture::new();
    let path = five(&f, "task", 2);
    f.capture();
    assert_eq!(accepted(&f), 5);
    fs::remove_file(path).unwrap();
    f.reopen();
    f.capture();
    assert_eq!(accepted(&f), 5);
    assert_eq!(f.scalar::<i64>("SELECT is_missing FROM ledger_sources"), 1);
}

#[test]
fn newer_session_header_does_not_reverse_ordered_inherited_history() {
    let mut f = Fixture::new();
    append(&f.source("task"), &shifted(0, -1, 2));
    f.capture();
    assert_eq!(accepted(&f), 1);
}

#[test]
fn superseding_only_the_nonwinner_restores_all_surviving_identities() {
    let mut f = Fixture::new();
    five(&f, "a", 2);
    five(&f, "b", 4);
    f.capture();
    assert_eq!(
        f.scalar::<i64>("SELECT sum(conflict) FROM ledger_speed_identities"),
        5
    );
    let winner: i64 = f.scalar("SELECT generation_id FROM ledger_speed_identities LIMIT 1");
    assert_eq!(f.db.execute("UPDATE ledger_generations SET status='superseded' WHERE status='trusted' AND generation_id!=?", [winner]).unwrap(), 1);
    f.recover();
    assert_eq!(
        f.db.query_row(
            "SELECT count(*) FROM ledger_speed_identities WHERE conflict=0 AND generation_id=?",
            [winner],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        5
    );
}

#[test]
fn interrupted_or_reversed_pair_never_becomes_measurable() {
    for gap in ["invalid", "new_turn", "reversed", "reversed_context"] {
        let mut f = Fixture::new();
        let path = f.source("task");
        let mut rows = response(0);
        match gap {
            "new_turn" => rows.insert(
                5,
                json!({"type":"turn_context","timestamp":rows[5]["timestamp"],
                "payload":{"turn_id":"new","model":"gpt-6.1-sol"}}),
            ),
            "reversed" => rows[5]["timestamp"] = rows[0]["timestamp"].clone(),
            "reversed_context" => rows.insert(
                1,
                json!({"type":"turn_context","timestamp":"2026-10-08T11:00:00Z",
                "payload":rows[0]["payload"]}),
            ),
            _ => {}
        }
        let count = rows.pop().unwrap();
        append(&path, &rows);
        if gap == "invalid" {
            use std::io::Write;
            let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
            file.write_all(b"{invalid gap\n").unwrap();
        }
        append(&path, &[count]);
        f.capture();
        let reason = if gap.starts_with("reversed") {
            "reversed_timestamp_order"
        } else {
            "incomplete_response_boundary"
        };
        assert_eq!(f.reason(), reason, "{gap}");
    }
}

#[test]
fn conflicting_turn_after_content_survives_restart_before_response_record() {
    for size in [20, 10_000] {
        let mut facts = vec![];
        for restart in [false, true] {
            let mut f = Fixture::new();
            let path = f.source("task");
            let mut rows = response(0);
            rows[3]["payload"]["content"] = json!([{"text":"x".repeat(size)}]);
            rows[3]["payload"]["internal_chat_message_metadata_passthrough"] =
                json!({"turn_id":"WRONG-TURN"});
            let raw = rows[3].to_string();
            assert!(raw.find("WRONG-TURN").unwrap() > size);
            append(&path, &rows[..4]);
            if restart {
                f.capture();
                assert_eq!(
                    f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts"),
                    0
                );
                f.reopen();
            }
            append(&path, &rows[4..]);
            f.capture();
            facts.push(single_fact(&f, "mixed_or_missing_output_timestamp"));
        }
        assert_eq!(facts[0], facts[1]);
    }
}
