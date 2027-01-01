//! Admission and post-install checks for semantic language rebuilds. Unlike
//! a guard-verified append, a replay never copies old operations by ID.
use super::{
    Changes, ImageBatch, Operation, artifacts, publication,
    replay_proof::{CONFLICT, Step, digest},
    store,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

/// Immutable accounting for one trusted source at the start of a replay.
pub struct ImageReplay {
    key: String,
    facts: Changes,
    pending: Vec<Operation>,
}

impl ImageReplay {
    /// Check the parser cache and the normalized generation in both
    /// directions. A cache-only row is not evidence, and a ledger-only row
    /// cannot be discarded just because the parser no longer has it.
    pub fn load(db: &Connection, key: &str, generation: i64, offset: u64) -> Result<Self> {
        let (cached, normalized, pending): (i64, i64, Value) = db
            .prepare_cached(
                "SELECT (SELECT count(*) FROM image_operations WHERE file_key=?1),
                    (SELECT count(*) FROM ledger_image_events WHERE generation_id=?2),
                    coalesce((SELECT json_extract(state_json,'$.image_capture')
                              FROM parser_checkpoints WHERE file_key=?1),'[]')",
            )?
            .query_row(params![key, generation], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        ensure!(cached == normalized, CONFLICT);
        let pending = ImageBatch::new(pending.as_array().context(CONFLICT)?)?.pending;
        let mut facts = Changes::new();
        if cached != 0 || !pending.is_empty() {
            publication::verified_prefix(db, key, generation, offset)?;
            let mut query = db.prepare_cached(MATCHING_ROWS)?;
            let mut rows = query.query(params![key, generation])?;
            while let Some(row) = rows.next()? {
                let op = read(row)?;
                facts.insert(op.tool_call_id.clone(), op);
            }
            ensure!(i64::try_from(facts.len())? == cached, CONFLICT);
            for op in &pending {
                let expected = resolved(db, key, op.clone())?;
                ensure!(facts.get(&op.tool_call_id) == Some(&expected), CONFLICT);
            }
        }
        Ok(Self {
            key: key.into(),
            facts,
            pending,
        })
    }

    /// Bind both the resumable cursor and the final generation receipt to
    /// the canonical facts, not to row IDs or incidental JSON key order.
    pub fn fingerprint(&self) -> String {
        digest(json!([self.key, self.facts, self.pending]))
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Fold all completed, chain-checked chunks before the last slice. A
    /// successful proof adds any re-proved backfill projections to the final
    /// slice for publication and returns the expected fingerprint and whether
    /// a previously pending call now requires a verified suffix.
    pub fn verify(
        &self,
        db: &Connection,
        target: &str,
        chunks: impl Iterator<Item = Result<ImageBatch>>,
        tail: &mut ImageBatch,
        pending: &[Value],
    ) -> Result<(String, bool)> {
        ensure!(self.key == target || self.facts.is_empty(), CONFLICT);
        let mut batch = ImageBatch::default();
        for chunk in chunks {
            batch.extend(chunk?);
        }
        batch.extend(tail.clone());
        ensure!(batch.pending()? == pending, CONFLICT);
        let settlements = batch.prove(&self.pending)?;
        let mut facts = Changes::new();
        for (id, op) in batch.changes {
            facts.insert(id, resolved(db, target, op)?);
        }
        // Only restore a *previously dual-recorded* completion, not every
        // wrapper. Both projections must independently match the trusted
        // generation, including their own timestamps, kinds and evidence.
        let mut restored = Changes::new();
        for (call, item) in batch.steps.iter().filter_map(|s| s.paired_item()) {
            let id = &item.tool_call_id;
            let Some(old) = self.facts.get(id) else {
                continue;
            };
            if facts.contains_key(id) {
                continue;
            }
            let wrapper = facts.get(call).context(CONFLICT)?;
            let receipt = resolved(db, target, item.clone())?;
            ensure!(
                receipt.is_item()
                    && receipt == *old
                    && self.facts.get(call) == Some(wrapper)
                    && wrapper.task_id == receipt.task_id
                    && wrapper.turn_id == receipt.turn_id
                    && wrapper.usage["image_item_hash"] == receipt.usage["image_item_hash"],
                CONFLICT
            );
            facts.insert(id.clone(), receipt);
            restored.insert(id.clone(), item.clone());
        }
        for (id, old) in &self.facts {
            let new = facts.get(id).context(CONFLICT)?;
            let pending_before = self.pending.iter().find(|op| op.tool_call_id == *id);
            let pending_after = batch.pending.iter().find(|op| op.tool_call_id == *id);
            if old == new || new.prior_extension().as_ref() == Some(old) {
                ensure!(pending_before == pending_after, CONFLICT);
            } else {
                ensure!(
                    settlements.contains(id)
                        && pending_after.is_none()
                        && valid_settlement(old, new),
                    CONFLICT
                );
            }
        }
        for (id, op) in restored {
            tail.steps.push(Step::image_item(&op));
            tail.changes.insert(id, op);
        }
        let expected = Self {
            key: target.into(),
            facts,
            pending: batch.pending,
        };
        Ok((expected.fingerprint(), !settlements.is_empty()))
    }
}

fn resolved(db: &Connection, key: &str, mut op: Operation) -> Result<Operation> {
    (op.project_key, op.project_label) = store::attribution(db, key, &op)?;
    Ok(op)
}

// The approved result can supply output dimensions, format, quality, count,
// model and usage. It cannot change the invocation's owner or erase evidence.
fn valid_settlement(old: &Operation, new: &Operation) -> bool {
    old.outcome == "attempted"
        && matches!(new.outcome.as_str(), "succeeded" | "failed")
        && old.tool_call_id == new.tool_call_id
        && old.timestamp == new.timestamp
        && old.task_id == new.task_id
        && old.root_task_id == new.root_task_id
        && old.usage_role == new.usage_role
        && old.turn_id == new.turn_id
        && old.project_key == new.project_key
        && old.project_label == new.project_label
        && old.kind == new.kind
        && new.evidence.starts_with(&old.evidence)
        && old.usage.as_object().is_some_and(|usage| {
            usage
                .iter()
                .all(|(k, v)| v.is_null() || new.usage.get(k) == Some(v))
        })
}

// Compare every shared column. The remaining normalized fields (micros
// and model resolution) are checked with publication's own derivations.
const MATCHING_ROWS: &str = "
    SELECT c.tool_call_id,c.timestamp,c.task_id,c.root_task_id,c.usage_role,c.turn_id,
           c.project_key,c.project_label,c.kind,c.outcome,c.output_count,c.output_width,
           c.output_height,c.output_format,c.quality,c.evidence_json,c.usage_json,
           e.timestamp_us,e.model_family,e.model_variant,e.model_raw_identity
    FROM image_operations c JOIN ledger_image_events e
        ON e.generation_id=?2 AND e.tool_call_id=c.tool_call_id
    JOIN ledger_projects p ON p.project_id=e.project_id
    WHERE c.file_key=?1 AND c.timestamp=e.timestamp AND c.timestamp_us=e.timestamp_us
      AND c.task_id=e.task_id AND c.root_task_id=e.root_task_id AND c.usage_role=e.usage_role
      AND c.turn_id=e.turn_id AND c.project_key=p.project_key AND c.kind=e.kind
      AND c.outcome=e.outcome AND c.output_count=e.output_count
      AND c.output_width IS e.output_width AND c.output_height IS e.output_height
      AND c.output_format=e.output_format AND c.quality=e.quality
      AND c.evidence_json=e.evidence_json AND c.usage_json=e.usage_json";

fn read(row: &rusqlite::Row<'_>) -> Result<Operation> {
    let op = Operation {
        tool_call_id: row.get(0)?,
        timestamp: row.get(1)?,
        task_id: row.get(2)?,
        root_task_id: row.get(3)?,
        usage_role: row.get(4)?,
        turn_id: row.get(5)?,
        project_key: row.get(6)?,
        project_label: row.get(7)?,
        kind: row.get(8)?,
        outcome: row.get(9)?,
        output_count: row.get(10)?,
        output_width: row.get(11)?,
        output_height: row.get(12)?,
        output_format: row.get(13)?,
        quality: row.get(14)?,
        evidence: serde_json::from_str(&row.get::<_, String>(15)?).context(CONFLICT)?,
        usage: serde_json::from_str(&row.get::<_, String>(16)?).context(CONFLICT)?,
    };
    ensure!(
        store::micros(&op)? == row.get::<_, i64>(17)?
            && artifacts::model(&op.evidence) == (row.get(18)?, row.get(19)?, row.get(20)?),
        CONFLICT
    );
    Ok(op)
}
