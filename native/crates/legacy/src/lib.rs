//! Import pre-ledger parser caches, not ledger schema upgrades.
mod authority;
mod events;
mod guards;
mod history;
mod images;
mod merge;
mod normalize;
mod paths;
mod source;
mod transitions;

use anyhow::{Context, Result};
pub use history::InvalidPrecedence;
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::{Value, json};
use source::Cache;
use std::path::Path;

pub fn plan(root: &Path, home: &Path) -> Result<Value> {
    let path = paths::ledger(root, home)?;
    let caches = source::discover(root, home)?;
    let db = if path.try_exists()? {
        Some(usage_ledger::open_reader(&path)?)
    } else {
        None
    };
    let tx = db
        .as_ref()
        .map(Connection::unchecked_transaction)
        .transpose()?;
    let plan = history::build(
        tx.as_deref(),
        path.to_str().context("non-UTF8 ledger path")?,
        &caches,
        None,
    )?;
    for cache in caches {
        cache.verify(root)?;
    }
    Ok(plan)
}

pub fn migrate(root: &Path, home: &Path, precedence: &Value) -> Result<Value> {
    let path = paths::ledger(root, home)?;
    let ledger = path.to_str().context("non-UTF8 ledger path")?;
    let choices = history::choices(precedence)?;
    let _lock = usage_ledger::try_lock_refresh(&path)?;
    let caches = source::discover(root, home)?;
    let mut db = usage_ledger::open_writer(&path)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let plan = history::build(Some(&tx), ledger, &caches, Some(&choices))?;
    let mut active = None;
    let started = chrono::Utc::now().to_rfc3339();
    let result = (|| -> Result<Value> {
        let mut todo = vec![];
        for (i, cache) in caches.iter().enumerate() {
            if !completed(&tx, cache)? {
                todo.push(i);
            }
        }
        let mut changes = merge::Changes::new();
        if !todo.is_empty() {
            let mut seen = transitions::prune(&tx, ledger, &choices)?;
            for (i, cache) in caches.iter().enumerate() {
                active = Some(i);
                if todo.contains(&i) {
                    let counts = merge::merge(&tx, cache, i, &choices, &mut changes)?;
                    audit(&tx, cache, &started, "completed", &counts)?;
                } else if !choices.values().any(|path| path == &cache.path) {
                    continue;
                }
                transitions::merge(&tx, &cache.db, &cache.path, &choices, &mut seen)?;
            }
        }
        merge::recover(&tx, &caches, &mut changes)?;
        authority::check(&tx, &changes, &mut active)?;
        let (changed, pins) = normalize::sync(root, &tx, &changes, &mut active)?;
        let revision = if changed {
            usage_ledger::advance(&tx)?
        } else {
            usage_ledger::revision(&tx)?
        };
        for (i, cache) in caches.iter().enumerate() {
            active = Some(i);
            cache.verify(root)?;
        }
        for (i, pin) in pins {
            active = Some(i);
            pin.verify(root)?;
        }
        usage_ledger::file_identity(&tx)?;
        Ok(
            json!({"imported_caches":todo.len(),"skipped_caches":caches.len()-todo.len(),
            "ledger_revision":revision,"ledger_changed":changed,"plan":plan}),
        )
    })();
    match result {
        Ok(value) => {
            tx.commit()?;
            Ok(value)
        }
        Err(error) => {
            tx.rollback()?;
            if let Some(i) = active {
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                // A subsequent failed repair must not erase the original receipt.
                if !completed(&tx, &caches[i])? {
                    audit(
                        &tx,
                        &caches[i],
                        &started,
                        "failed",
                        &json!({"error":error.to_string()}),
                    )?;
                }
                tx.commit()?;
            }
            Err(error)
        }
    }
}

fn completed(db: &Connection, cache: &Cache) -> Result<bool> {
    Ok(db
        .prepare_cached(
            "select 1 from migration_audit where source_path=? and source_digest=?
        and outcome='completed'",
        )?
        .exists((&cache.path, &cache.digest))?)
}

fn audit(
    db: &Connection,
    cache: &Cache,
    started: &str,
    outcome: &str,
    detail: &Value,
) -> Result<()> {
    db.prepare_cached("insert into migration_audit(source_path,source_digest,started_at,completed_at,outcome,detail_json)
        values(?,?,?,?,?,?) on conflict(source_path,source_digest) do update set
        started_at=excluded.started_at,completed_at=excluded.completed_at,
        outcome=excluded.outcome,detail_json=excluded.detail_json")?
        .execute(params![cache.path,cache.digest,started,chrono::Utc::now().to_rfc3339(),outcome,detail.to_string()])?;
    Ok(())
}
