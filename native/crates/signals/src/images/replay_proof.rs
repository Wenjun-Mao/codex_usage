//! A final operation alone cannot distinguish a matched suffix from a new
//! direct operation that happens to reuse the same call ID. Retain only the
//! transition and digest in the staged chain. On replay, a matched typed
//! completion can also prove an independently backfilled allowlisted item.
use super::{ImageBatch, Operation};
use crate::{encoding::dump, session::Session};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const CONFLICT: &str = "stale append checkpoint: conflicting image accounting";

pub(super) fn digest(value: Value) -> String {
    hex::encode(Sha256::digest(dump(&value, true)))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Phase {
    Invoke,
    Update,
    Settle,
    SettleWithItem(Box<Operation>),
    Direct,
    ImageItem(String),
    Invalid,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Step {
    call: String,
    phase: Phase,
    fingerprint: String,
}

impl Step {
    pub(super) fn image_item(op: &Operation) -> Self {
        let mut facts = json!(op);
        let fingerprint = digest(facts.clone());
        facts["timestamp"] = Value::Null;
        Self {
            call: op.tool_call_id.clone(),
            phase: Phase::ImageItem(digest(facts)),
            fingerprint,
        }
    }

    pub(super) fn paired_item(&self) -> Option<(&str, &Operation)> {
        match &self.phase {
            Phase::SettleWithItem(item) => Some((&self.call, item)),
            _ => None,
        }
    }

    pub(super) fn new(
        session: &Session,
        kind: &str,
        op: &Operation,
        item: Option<Operation>,
    ) -> Self {
        let pending = op.outcome == "attempted";
        let meta = &session.metadata;
        let root = [
            &meta.parent_thread_id,
            &session.root_session_id,
            &meta.session_id,
        ]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or(&meta.session_id);
        let phase = match kind {
            "function_call" | "custom_tool_call" if pending => Phase::Invoke,
            "item_completed" if op.is_item() => return Self::image_item(op),
            "function_call_output" | "custom_tool_call_output" | "item_completed"
                if op.task_id == meta.session_id
                    && op.root_task_id == *root
                    && (op.usage_role == "subagent") == meta.is_subagent
                    && op.project_key == meta.project().0
                    && op.turn_id == session.current_turn_id =>
            {
                if pending {
                    Phase::Update
                } else if let Some(receipt) = item.filter(Operation::is_item) {
                    Phase::SettleWithItem(Box::new(receipt))
                } else {
                    Phase::Settle
                }
            }
            _ if kind.contains("image") && kind.contains("generation") => Phase::Direct,
            _ => Phase::Invalid,
        };
        Self {
            call: op.tool_call_id.clone(),
            phase,
            fingerprint: digest(json!(op)),
        }
    }
}

impl ImageBatch {
    /// Replay the *whole* chain, not just the final slice. Each invocation
    /// opens once, every result requires a live call, and the final pending
    /// queue and operation map must match exactly (including pending order).
    pub(super) fn prove(&self, prior: &[Operation]) -> Result<BTreeSet<String>> {
        let prior: BTreeMap<_, _> = prior
            .iter()
            .map(|op| (op.tool_call_id.as_str(), digest(json!(op))))
            .collect();
        let mut pending = Vec::new();
        let mut last = BTreeMap::new();
        let mut items = BTreeMap::new();
        let mut matched = BTreeSet::new();
        for step in &self.steps {
            let id = step.call.as_str();
            let previous = last.insert(id, &step.fingerprint);
            let was_pending = pending.iter().position(|&key| key == id);
            match step.phase {
                Phase::Direct => ensure!(previous.is_none(), CONFLICT),
                Phase::ImageItem(ref facts) => {
                    if let Some(first) = previous {
                        ensure!(items.get(id) == Some(&facts), CONFLICT);
                        last.insert(id, first);
                    } else {
                        items.insert(id, facts);
                    }
                }
                Phase::Invoke => {
                    ensure!(previous.is_none(), CONFLICT);
                    pending.push(id);
                }
                Phase::Update | Phase::Settle | Phase::SettleWithItem(_) => {
                    pending.remove(was_pending.context(CONFLICT)?);
                    if matches!(step.phase, Phase::Update) {
                        pending.push(id);
                    } else if previous == prior.get(id) {
                        matched.insert(id.to_owned());
                    }
                }
                Phase::Invalid => anyhow::bail!(CONFLICT),
            }
        }
        ensure!(
            last.len() == self.changes.len() && pending.len() == self.pending.len(),
            CONFLICT
        );
        for (id, op) in &self.changes {
            ensure!(
                op.tool_call_id == *id
                    && last.get(id.as_str()).copied() == Some(&digest(json!(op))),
                CONFLICT
            );
        }
        for (id, op) in pending.into_iter().zip(&self.pending) {
            ensure!(
                id == op.tool_call_id && self.changes.get(id) == Some(op),
                CONFLICT
            );
        }
        Ok(matched)
    }
}
