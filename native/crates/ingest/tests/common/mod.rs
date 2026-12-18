#![allow(dead_code)]
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

pub const THREAD: &str = "11111111-1111-4111-8111-111111111111";
pub const PAGE: &str = "22222222-2222-4222-8222-222222222222";
pub const TIME: &str = "2026-10-13T01:00:00Z";

pub struct Fixture {
    pub root: tempfile::TempDir,
    pub home: PathBuf,
    pub path: PathBuf,
}

pub fn setup() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("synthetic");
    fs::create_dir_all(home.join("sessions")).unwrap();
    let path = home.join("private/ledger.sqlite");
    Fixture { home, path, root }
}

impl Fixture {
    pub fn open(&self) -> Connection {
        usage_ledger::open_writer(&self.path).unwrap()
    }
    pub fn capture(&self) -> Value {
        let mut db = self.open();
        usage_ingest::capture(&mut db, &self.home, false).unwrap()
    }
    pub fn file(&self, name: &str) -> PathBuf {
        self.home.join("sessions").join(name)
    }
    pub fn rollout(&self, page: &str) -> PathBuf {
        let suffix = if page == THREAD {
            String::new()
        } else {
            format!("_{page}")
        };
        self.file(&format!(
            "rollout-2026-10-13T00-00-00-{THREAD}{suffix}.jsonl"
        ))
    }
    pub fn corpus(&self) -> (PathBuf, PathBuf) {
        let base = self.rollout(THREAD);
        let page = self.rollout(PAGE);
        append(&base, &[header(None), token(100, 1)]);
        append(
            &page,
            &[
                header(Some(boundary(THREAD, 2, &base))),
                turn("turn", "gpt-6.2-sol", 3),
                token(120, 4),
                token(150, 5),
            ],
        );
        (base, page)
    }
    pub fn totals(&self) -> Vec<i64> {
        let db = self.open();
        db.prepare("select total_tokens from ledger_usage_events join ledger_generations using(generation_id)
 where status='trusted' order by event_id").unwrap().query_map([],|r|r.get(0)).unwrap()
 .collect::<rusqlite::Result<_>>().unwrap()
    }
    pub fn scalar<T: rusqlite::types::FromSql>(&self, sql: &str) -> T {
        self.open().query_row(sql, [], |r| r.get(0)).unwrap()
    }
    pub fn revision(&self) -> i64 {
        usage_ledger::revision(&self.open()).unwrap()
    }
    pub fn state(&self) -> Value {
        let s:String=self.scalar("select state_json from parser_checkpoints where file_key like 'codex-usage:page:%' limit 1");
        serde_json::from_str(&s).unwrap()
    }
}

pub fn append(path: &Path, rows: &[Value]) {
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    for row in rows {
        writeln!(f, "{row}").unwrap();
    }
}
pub fn header(base: Option<Value>) -> Value {
    json!({"type":"session_meta","timestamp":TIME,"payload":{"id":THREAD,"history_mode":"paginated","history_base":base,
 "cwd":"D:\\Projects\\Demo"},"ordinal":base.as_ref().map_or(0,|b|b["end_ordinal_exclusive"].as_u64().unwrap())})
}
pub fn boundary(id: &str, end: u64, path: &Path) -> Value {
    json!({"thread_id":id,"end_ordinal_exclusive":end,"end_byte_offset":path.metadata().unwrap().len()})
}
pub fn meta(id: &str) -> Value {
    json!({"type":"session_meta","timestamp":TIME,"payload":{"id":id,"cwd":"D:\\Projects\\Demo"}})
}
pub fn turn(id: &str, model: &str, ord: u64) -> Value {
    json!({"type":"turn_context","ordinal":ord,"payload":{"turn_id":id,"model":model}})
}
pub fn token(total: i64, ord: u64) -> Value {
    json!({"type":"event_msg","timestamp":TIME,"ordinal":ord,
 "payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":total,"output_tokens":0,"total_tokens":total}}}})
}
pub fn replace(path: &Path, tail: &[Value]) {
    let other = path.with_extension("tmp");
    fs::copy(path, &other).unwrap();
    append(&other, tail);
    fs::rename(&other, path).unwrap();
}
