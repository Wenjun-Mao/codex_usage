//! Incremental image and response timing capture.
//!
//! Ingest contract (one serial writer, in its language transaction):
//! 1. Parse with `let mut images = ImageBatch::new(&state.image_capture)?;`.
//!    After rebound acceptance, call
//!    `images.observe(home, &row, reader.bytes(), &state)?;` for Json;
//!    `images.prefix(home, reader.bytes(), &state)?;` for Skip/Drain only
//!    when not continuing a drain. `home` is the sessions root's parent.
//!    `Reader::bytes(&self) -> &[u8]` borrows its existing row buffer.
//!    Keep item_completed and direct image_generation_call exact. Only drain
//!    tool results after a full 4096-byte prefix, never short partial rows.
//!    The language projection need not include tool arguments or output.
//! 2. Set `state.image_capture = images.pending()?;` before serializing and
//!    digesting the shared checkpoint. Parsed and staged chunks carry
//!    `images: ImageBatch`. Merge chunks with `ImageBatch::default()` and
//!    `batch.extend(chunk.images);`, followed by `batch.extend(parsed.images);`.
//! 3. At Store::publish entry for verified appends only (including rotated
//!    inodes) take `Some(verified_prefix(db, key, old_generation, old_offset)?)`;
//!    for a new source or semantic replay pass None. After installing the
//!    checkpoint and generation call `batch.publish(db, key, generation, prefix)?;`.
//!    Ingest owns the revision and commit.
//!
//! Call [recover] separately, after language publication, outside a transaction.
mod alignment;
mod archive;
mod backfill;
mod encoding;
mod images;
mod inventory;
mod opening;
mod projection;
mod recovery;
mod rows;
mod session;
mod settle;
mod source;
mod timing;

use anyhow::{Result, ensure};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};
use source::Stats;
use std::path::Path;

pub use archive::ArchiveTiming;
pub use backfill::image_status;
pub use images::{ImageBatch, ImageReplay, VerifiedPrefix, verified_prefix};
pub use projection::Compaction;

/// Capture the four historical slots as one publication. The caller owns
/// writer admission. Speed-only work never advances the monetary revision.
pub fn recover(db: &mut Connection, home: &Path) -> Result<Value> {
    Ok(recover_with_backlog(db, home)?.0)
}

/// Permit continuation only after a parser actually advanced. Missing files,
/// invalid checkpoints and partial coverage alone never drive more I/O.
pub fn recover_with_backlog(db: &mut Connection, home: &Path) -> Result<(Value, bool)> {
    let home = std::path::absolute(home)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(
        inventory::meta(&tx, "speed_metric_version")?.as_deref() == Some("1"),
        "unsupported timing metric"
    );
    let mut stats = Stats::default();
    inventory::adopt(&tx)?;
    if inventory::reconcile(&tx)? {
        settle::touch(&tx)?;
        stats.changed = true;
    }
    let mut images = backfill::Queue::load(&tx, &home)?;
    let before = images.progress();
    let mut image_changed = false;
    for slot in 0..4 {
        let image_slot = slot == 0 || slot > 1 && images.ready();
        if image_slot {
            image_changed |= images.slice(&tx, &home)?;
        } else {
            image_changed |= recovery::slice(&tx, &home, &mut stats, source::SLICE)?;
        }
    }
    // Inventory-only updates refresh coverage but are not a new usage event.
    let more = images.ready() && images.progress() > before;
    images.save(&tx)?;
    if image_changed {
        usage_ledger::advance(&tx)?;
    }
    tx.commit()?;
    Ok((serde_json::to_value(stats)?, more))
}

/// The serial capture worker may continue an admitted image backlog during
/// idle time. No language scan, timing recovery or quota request is made.
pub fn resume_images(db: &mut Connection, home: &Path) -> Result<bool> {
    let home = std::path::absolute(home)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut images = backfill::Queue::load(&tx, &home)?;
    let before = images.progress();
    let mut changed = false;
    for _ in 0..3 {
        if !images.ready() {
            break;
        }
        changed |= images.slice(&tx, &home)?;
    }
    let more = images.ready() && images.progress() > before;
    images.save(&tx)?;
    if changed {
        usage_ledger::advance(&tx)?;
    }
    tx.commit()?;
    Ok(more)
}

pub fn speed_status(db: &Connection) -> Result<Value> {
    let revision = inventory::meta(db, "speed_revision")?
        .as_deref()
        .unwrap_or("0")
        .parse::<i64>()?;
    let mut result = json!({"revision":revision,"metric_version":1,"complete":0,"pending":0,"unmeasurable":0,"reasons":{}});
    let mut stmt = db.prepare_cached(
        "SELECT coalesce(r.status,'pending'), coalesce(r.reason,''), count(*)
        FROM ledger_generations g LEFT JOIN speed_recovery r USING(generation_id)
        WHERE g.status='trusted' GROUP BY 1,2",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let status = r.get_ref(0)?.as_str()?;
        let reason = r.get_ref(1)?.as_str()?;
        let n = r.get::<_, i64>(2)?;
        ensure!(
            matches!(status, "complete" | "pending" | "unmeasurable"),
            "unknown speed coverage state"
        );
        result[status] = json!(result[status].as_i64().unwrap_or_default() + n);
        if !reason.is_empty() {
            result["reasons"][reason] =
                json!(result["reasons"][reason].as_i64().unwrap_or_default() + n);
        }
    }
    Ok(result)
}
