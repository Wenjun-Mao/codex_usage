//! Account metadata collection and bounded task quota recovery.
mod credits;
mod diagnostics;
mod discovery;
mod model;
mod time;
pub use model::stamp;
pub use time::event_time;
mod process;
mod recovery;
mod rpc;
mod store;

use anyhow::Result;
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::Value;
use std::path::Path;

pub use diagnostics::diagnostics;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Called before parsing. No SQLite write lock is held during the RPC.
pub fn capture(db: &mut Connection, home: &Path, run_id: i64) -> Result<()> {
    store_readout(db, run_id, rpc::probe(home))
}

/// Complete RPC before taking a ledger writer. Explicit executable policy
/// never falls back to ambient app discovery (including when None).
pub struct Probe(rpc::Readout);
impl Probe {
    /// Only the managed agent opts in to local Codex installation discovery.
    pub fn discover(home: &Path) -> Self {
        Self(rpc::probe(home))
    }

    pub fn run(home: &Path, executable: Option<&Path>) -> Self {
        Self(rpc::probe_from(
            home,
            executable.into_iter().map(|p| p.as_os_str().to_os_string()),
        ))
    }

    pub fn publish(self, db: &mut Connection, run_id: i64) -> Result<()> {
        store_readout(db, run_id, self.0)
    }
}

fn store_readout(db: &mut Connection, run_id: i64, read: rpc::Readout) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "insert into quota_reads(capture_run_id,timestamp,plan,lifetime_tokens,diagnostics)
         values(?,?,?,?,?)",
        params![
            run_id,
            read.timestamp,
            read.plan,
            read.lifetime,
            read.diagnostics
        ],
    )?;
    let id = tx.last_insert_rowid();
    let source = format!("read:{id}");
    for point in read.points {
        store::plain(&tx, &source, &point, "live")?;
    }
    let c = read.credits;
    tx.execute(
        "insert into credit_observations values(?,?,?,?,?)",
        params![id, c.balance, c.has_credits, c.unlimited, c.diagnostic],
    )?;
    usage_ledger::advance(&tx)?;
    tx.commit()?;
    Ok(())
}

/// Hold only allowlisted evidence while parsing outside a write transaction.
#[derive(Default)]
pub struct QuotaCache(Vec<model::Observation>);

impl QuotaCache {
    pub fn projected_bytes(&self) -> usize {
        self.0
            .iter()
            .map(|o| {
                std::mem::size_of_val(o)
                    + o.timestamp.len()
                    + o.slot.len()
                    + o.limit_id.len()
                    + o.plan.len()
            })
            .sum()
    }

    pub fn extend(&mut self, other: Self) {
        self.0.extend(other.0);
    }

    /// Observe a complete event, including token_count without usage counters.
    pub fn observe(&mut self, event: &Value) {
        self.0.extend(model::rollout(event));
    }

    /// Stage in the same transaction as the corresponding parser checkpoint.
    pub fn stage(&self, db: &Connection, file_key: &str) -> Result<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        let mut insert = db.prepare_cached("insert or ignore into quota_cache values (?,?,?)")?;
        for point in &self.0 {
            insert.execute(params![file_key, point.key(false), point.canonical(false)])?;
        }
        Ok(())
    }
}

/// Single-event equivalent for callers already inside the parser transaction.
pub fn cache_event(db: &Connection, file_key: &str, event: &Value) -> Result<()> {
    QuotaCache(model::rollout(event)).stage(db, file_key)
}

/// Publish parser evidence and newest-first endpoint receipts as one revision.
pub fn recover(db: &mut Connection, home: &Path) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    store::synchronize(&tx)?;
    recovery::recover(&tx, home)?;
    usage_ledger::advance(&tx)?;
    tx.commit()?;
    Ok(())
}
