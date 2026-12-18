#![allow(dead_code)]
use anyhow::Result;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub struct Fixture {
    _tmp: tempfile::TempDir,
    pub root: PathBuf,
    pub home: PathBuf,
    pub ledger: PathBuf,
    pub cache: PathBuf,
    pub editor: PathBuf,
}

impl Fixture {
    pub fn new() -> Result<Self> {
        let tmp = tempfile::tempdir()?;
        // SQLite's Python file: URI treats the '?' of a verbatim Windows
        // prefix as the start of the query. Use the normal client spelling.
        #[cfg(windows)]
        let root = usage_profile::canonical(tmp.path())?;
        #[cfg(not(windows))]
        let root = tmp.path().canonicalize()?;
        let home = root.join("synthetic");
        fs::create_dir(&home)?;
        let ledger = home.join(".codex-usage").join("usage-ledger.sqlite3");
        let cache = home
            .join(".codex-usage-cache")
            .join("usage-cache-v9.sqlite3");
        let base = if cfg!(target_os = "macos") {
            root.join("Library/Application Support")
        } else if cfg!(windows) {
            root.join("AppData").join("Roaming")
        } else {
            root.join(".config")
        };
        let editor = base
            .join("Code")
            .join("User")
            .join("globalStorage")
            .join("wenjun-mao.codex-usage-dashboard")
            .join("cache")
            .join("usage-cache-v9.sqlite3");
        Ok(Self {
            _tmp: tmp,
            root,
            home,
            ledger,
            cache,
            editor,
        })
    }
    pub fn plan(&self) -> Result<Value> {
        usage_legacy::plan(&self.root, &self.home)
    }
    pub fn run(&self, choices: Value) -> Result<Value> {
        usage_legacy::migrate(&self.root, &self.home, &choices)
    }
    pub fn db(&self) -> Result<Connection> {
        usage_ledger::open_writer(&self.ledger)
    }
    pub fn scalar<T: rusqlite::types::FromSql>(&self, query: &str) -> Result<T> {
        Ok(usage_ledger::open_reader(&self.ledger)?.query_row(query, [], |r| r.get(0))?)
    }
    pub fn visible(&self) -> Result<i64> {
        let db = usage_ledger::open_reader(&self.ledger)?;
        let tx = db.unchecked_transaction()?;
        let selection = usage_query::Selection::parse(
            &Default::default(),
            &json!({"timezone":"UTC"}),
            "2026-09-03T00:00:00Z".parse()?,
        )?;
        let prices = usage_account::price_book(&tx)?;
        Ok(usage_query::summarize(&tx, &selection, &prices)?
            .all
            .total
            .total())
    }
}

pub fn make(path: &Path, key: &str, tokens: &[i64]) -> Result<PathBuf> {
    fs::create_dir_all(path.parent().unwrap())?;
    let schema: Value = serde_json::from_str(include_str!("../../../ledger/src/schema7.json"))?;
    let db = Connection::open(path)?;
    for row in schema["base"].as_array().unwrap() {
        if row[0] == "table"
            && matches!(
                row[1].as_str().unwrap(),
                "schema_meta"
                    | "files"
                    | "parser_checkpoints"
                    | "usage_records"
                    | "session_metadata"
                    | "transition_candidates"
                    | "project_transitions"
                    | "dirty_transition_tasks"
                    | "storage_files"
                    | "storage_content_diagnostics"
            )
        {
            db.execute_batch(row[3].as_str().unwrap())?;
        }
    }
    db.execute_batch("insert into schema_meta values('schema_version','8'),('parser_version','6'),('project_transition_version','2')")?;
    let dir = path.parent().unwrap().join("sessions");
    fs::create_dir_all(&dir)?;
    let raw = dir.join(format!("rollout-{key}.jsonl"));
    let bytes = format!("{}\n", json!({"type":"session_meta","payload":{"id":key}}));
    fs::write(&raw, &bytes)?;
    let hash = hex::encode(Sha256::digest(bytes.as_bytes()));
    let size = bytes.len() as i64;
    db.execute(
        "insert into files values(?1,?2,?3,'active',?4,12,'parsed','seen',null,0,?1,'')",
        params![key, raw.to_str(), dir.to_str(), size],
    )?;
    db.execute(
        "insert into parser_checkpoints values(?1,?2,?3,0,'0','0',?4,?4,?1,'{}')",
        params![key, size, tokens.len() as i64, hash],
    )?;
    db.execute("insert into session_metadata values(?1,?2,?3,'active',0,?1,null,'demo','Demo','[]','','','',0,?4,0)",params![key,raw.to_str(),dir.to_str(),size])?;
    for (i, n) in tokens.iter().enumerate() {
        db.execute("insert into usage_records values(?1,?2,?3,'2026-09-02T10:03:00+00:00',1788343380000000,?1,
          null,'gpt-5.6-sol',null,null,'demo','Demo','[]',null,null,null,null,'root',?4,0,0,0,0,?4)",
          params![key,raw.to_str(),i as i64,n])?;
    }
    Ok(raw)
}
