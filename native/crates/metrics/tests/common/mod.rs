use anyhow::Result;
use rusqlite::Connection;
use serde_json::json;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use usage_metrics::Filter;
use usage_query::{Query, Selection};

pub fn database() -> Result<(Connection, TempDir)> {
    let temp = tempfile::tempdir()?;
    let db = usage_ledger::open_writer(&temp.path().join(".codex-usage/usage-ledger.sqlite3"))?;
    db.execute_batch(include_str!("../fixture.sql"))?;
    Ok((db, temp))
}

pub fn filter() -> Result<Filter<'static>> {
    let s = Selection::parse(
        &Query::new(),
        &json!({"timezone":"America/Toronto"}),
        "2026-11-03T12:00:00Z".parse()?,
    )?;
    Ok(Filter {
        start_us: s.start_us,
        end_us: s.end_us,
        timezone: s.timezone,
        projects: &[],
        transitions: true,
        theme: "day",
        scope: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    })
}

// Reference digests: same fixture.sql, Python ledger queries and renderers,
// with the navigation scope supplied by filter(). No normalization of HTML.
pub fn sha(s: &str) -> String {
    format!("{:x}", Sha256::digest(s))
}
