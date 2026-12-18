#![allow(dead_code)]
use chrono::{DateTime, SecondsFormat};
use rusqlite::{Connection, types::FromSql};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

pub const AT: i64 = 1791460800000;
pub struct Fixture {
    pub db: Connection,
    pub root: TempDir,
    pub home: PathBuf,
}

impl Fixture {
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().canonicalize().unwrap();
        fs::create_dir(home.join("sessions")).unwrap();
        let db = usage_ledger::open_writer(&home.join("ledger/db.sqlite3")).unwrap();
        Self { root, home, db }
    }
    pub fn reopen(&mut self) {
        self.db = usage_ledger::open_writer(&self.home.join("ledger/db.sqlite3")).unwrap();
    }
    pub fn source(&self, id: &str) -> PathBuf {
        let path = self
            .home
            .join("sessions")
            .join(format!("rollout-{id}.jsonl"));
        append(
            &path,
            &[
                json!({"type":"session_meta","timestamp":"2026-10-08T12:00:00+00:00",
            "payload":{"id":id,"cwd":"/synthetic/project","cli_version":"synthetic"}}),
            ],
        );
        path
    }
    pub fn language(&mut self) {
        usage_ingest::capture(&mut self.db, &self.home, false).unwrap();
    }
    pub fn recover(&mut self) -> Value {
        usage_signals::recover(&mut self.db, &self.home).unwrap()
    }
    pub fn capture(&mut self) -> Value {
        self.language();
        self.recover()
    }
    pub fn speed(&self) -> Value {
        usage_signals::speed_status(&self.db).unwrap()
    }
    pub fn images(&self) -> Value {
        usage_signals::image_status(&self.db).unwrap()
    }
    pub fn scalar<T: FromSql>(&self, sql: &str) -> T {
        self.db.query_row(sql, [], |r| r.get(0)).unwrap()
    }
    pub fn revision(&self) -> i64 {
        usage_ledger::revision(&self.db).unwrap()
    }
    pub fn reason(&self) -> String {
        self.scalar("SELECT reason FROM ledger_speed_facts ORDER BY record_index LIMIT 1")
    }
    pub fn ensure_private(&self) {
        for table in [
            "ledger_meta",
            "speed_recovery",
            "image_operations",
            "ledger_image_events",
            "speed_cache_facts",
            "ledger_speed_facts",
        ] {
            let mut stmt = self.db.prepare(&format!("SELECT * FROM {table}")).unwrap();
            let n = stmt.column_count();
            let mut rows = stmt.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                for i in 0..n {
                    if let Ok(s) = row.get_ref(i).unwrap().as_str() {
                        for secret in ["PRIVATE", "SECRET", "input.png", "base64", "exec-f1d4"] {
                            assert!(!s.contains(secret), "unexpected content in {table}:{i}");
                        }
                    }
                }
            }
        }
    }
}

pub fn append(path: &Path, rows: &[Value]) {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    for row in rows {
        writeln!(file, "{row}").unwrap()
    }
}

fn at(ms: i64) -> String {
    DateTime::from_timestamp_millis(ms)
        .unwrap()
        .to_rfc3339_opts(
            if ms % 1000 == 0 {
                SecondsFormat::Secs
            } else {
                SecondsFormat::Micros
            },
            false,
        )
}

// scripts/observed_speed_fixture.py:response
pub fn response(index: i64) -> Vec<Value> {
    let base = AT + index * 30_000;
    let turn = format!("turn-{index}");
    let usage = json!({"input_tokens":100,"cached_input_tokens":20,"cache_write_input_tokens":5,
        "output_tokens":600,"reasoning_output_tokens":200,"total_tokens":700,
        "uncached_input_tokens":80,"ordinary_input_tokens":75});
    let mut total = usage.clone();
    for n in total.as_object_mut().unwrap().values_mut() {
        *n = json!(n.as_i64().unwrap() * (index + 1));
    }
    let row = |kind: &str, ms: i64, payload: Value| json!({"type":kind,"timestamp":at(base+ms),"payload":payload});
    let item = |kind: &str, id: &str, start: i64| {
        row(
            "event_msg",
            start + 1000,
            json!({
                "type":"item_completed","turn_id":turn,"started_at_ms":base+start,
                "completed_at_ms":base+start+1000,"item":{"type":kind,"id":format!("{id}-{index}")}
            }),
        )
    };
    vec![
        row(
            "turn_context",
            0,
            json!({"turn_id":turn,"model":"gpt-6.1-sol","effort":"medium"}),
        ),
        item("Reasoning", "reason", 0),
        item("AgentMessage", "answer", 1000),
        row(
            "response_item",
            2000,
            json!({"type":"message","role":"assistant","content":[{"text":"SYNTHETIC SECRET NOT STORED"}]}),
        ),
        row(
            "token_usage_record",
            2000,
            json!({"response_id":format!("response-{index}"),"turn_id":turn,"usage":usage}),
        ),
        row(
            "event_msg",
            2001,
            json!({"type":"token_count","info":{"total_token_usage":total,"last_token_usage":usage}}),
        ),
    ]
}
