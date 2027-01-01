//! Ingest owns row admission, source guard validation and the transaction.
//! Start a new/append parse with ImageBatch::new, a rebuild with for_replay.
//! Supply &state.image_capture to either constructor. Call observe
//! for accepted JSON rows, prefix for the first segment of Skip/Drain only,
//! then set state.image_capture = images.pending()? before hashing the state.
//! Stage chunks carry ImageBatch; merge their deltas in order, current last.
//! Before mutating the source on a verified append (including inode change),
//! capture verified_prefix(db, key, generation, offset). After installing
//! checkpoint + generation call batch.publish(db, key, generation, prefix).
//! A fresh parse or complete staged replay must supply None, never a prefix.

use super::{Changes, Operation, payload, replay_proof::Step};
use crate::{
    encoding::{iso, text, time},
    projection::Projection,
    session::{Metadata, Session},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};

const PREFIX: usize = 4096;

/// Content-free image changes in an accepted language slice. Only the
/// changes travel through staging: its parser state already owns pending.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ImageBatch {
    #[serde(skip)]
    replay: bool,
    #[serde(skip)]
    pub(super) pending: Vec<Operation>,
    pub(super) changes: Changes,
    pub(super) steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Context {
    metadata: Metadata,
    root_session_id: String,
    current_turn_id: String,
}

impl ImageBatch {
    /// Load the common schema-7 checkpoint format used by both writers.
    pub fn new(pending: &[Value]) -> Result<Self> {
        let mut seen = BTreeSet::new();
        let mut batch = Self::default();
        for value in pending {
            let op: Operation = serde_json::from_value(value.clone())?;
            ensure!(
                op.outcome == "attempted"
                    && !op.tool_call_id.is_empty()
                    && seen.insert(op.tool_call_id.clone())
                    && time(&Value::String(op.timestamp.clone())).is_some()
                    && op.usage == payload::usage(&op.usage)
                    && op.evidence.iter().all(valid_evidence),
                "invalid pending image operation"
            );
            batch.pending.push(op);
        }
        Ok(batch)
    }

    /// Only a replay must independently re-prove old backfilled receipts.
    pub fn for_replay(pending: &[Value]) -> Result<Self> {
        Ok(Self {
            replay: true,
            ..Self::new(pending)?
        })
    }

    /// Pending values belong to the parser checkpoint, not a separate cursor.
    pub fn pending(&self) -> Result<Vec<Value>> {
        Ok(self
            .pending
            .iter()
            .map(serde_json::to_value)
            .collect::<serde_json::Result<_>>()?)
    }

    /// An unchanged pending queue belongs to the cursor, not the chunk.
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty() && self.steps.is_empty()
    }

    /// Merge staged batches in source order. Later results replace attempts.
    pub fn extend(&mut self, next: Self) {
        for (id, op) in next.changes {
            op.put(id, &mut self.changes);
        }
        self.steps.extend(next.steps);
        self.pending = next.pending;
    }

    /// Use the language projection only to select relevant rows; names, IDs,
    /// results and invocation arguments are decoded from ephemeral raw bytes.
    pub fn observe(
        &mut self,
        home: &Path,
        row: &Value,
        raw: &[u8],
        state: &impl Serialize,
    ) -> Result<()> {
        let kind = text(&row["payload"]["type"]);
        match text(&row["type"]) {
            "response_item" if matches!(kind, "message" | "reasoning") => return Ok(()),
            "response_item"
                if self.pending.is_empty()
                    && !matches!(kind, "function_call" | "custom_tool_call")
                    && !(kind.contains("image") && kind.contains("generation")) =>
            {
                return Ok(());
            }
            "response_item"
                if raw.len() > PREFIX
                    && raw[..PREFIX].is_ascii()
                    && memchr::memmem::find(&raw[..PREFIX], b"\\u").is_none() =>
            {
                if self.bounded(home, &raw[..PREFIX], state)? {
                    return Ok(());
                }
            }
            "response_item" => {}
            "event_msg" if kind == "item_completed" => {
                if let Ok(event) = serde_json::from_slice::<super::extension::Envelope>(raw) {
                    let mut session = self.context(state)?;
                    let timestamp = time(&event.timestamp).map(iso).unwrap_or_default();
                    let mut delta = Changes::new();
                    let single = session.image_capture.len() == 1;
                    session.image_extension(home, &event.payload, &timestamp, &mut delta);
                    // A backfill may also have seen this exact completion on
                    // its own. Project it without invocation metadata; never
                    // publish a second operation just because it is possible.
                    let mut receipt = Changes::new();
                    if self.replay && single && session.image_capture.is_empty() && delta.len() == 1
                    {
                        session.image_extension(home, &event.payload, &timestamp, &mut receipt);
                    }
                    self.record(session, delta, kind, receipt.into_values().next());
                }
                return Ok(());
            }
            _ => return Ok(()),
        }
        let full = serde_json::from_slice::<Value>(raw)?;
        let mut session = self.context(state)?;
        let timestamp = time(&full["timestamp"]).map(iso).unwrap_or_default();
        let mut delta = Changes::new();
        session.image(home, &full, &timestamp, &mut delta);
        self.record(session, delta, kind, None);
        Ok(())
    }

    /// Observe the first bounded prefix, never a continuation of a drained
    /// row. An arbitrary string inside a message is not a tool invocation.
    pub fn prefix(&mut self, home: &Path, raw: &[u8], state: &impl Serialize) -> Result<()> {
        if self.pending.is_empty() && memchr::memmem::find(raw, b"image").is_none() {
            return Ok(());
        }
        let bytes = &raw[..raw.len().min(PREFIX)];
        if raw.len() <= PREFIX && raw.ends_with(b"\n") {
            if let Ok(row) = serde_json::from_slice::<Value>(raw) {
                self.observe(home, &row, raw, state)?;
            }
        } else if bytes.len() == PREFIX {
            self.bounded(home, bytes, state)?;
        }
        Ok(())
    }

    fn bounded(&mut self, home: &Path, raw: &[u8], state: &impl Serialize) -> Result<bool> {
        let projection = Projection::image_header(raw);
        let kind = text(&projection.value["payload"]["type"]);
        if projection.value["type"] != "response_item"
            || !matches!(
                kind,
                "function_call" | "function_call_output" | "custom_tool_call_output"
            )
        {
            return Ok(false);
        }
        let mut session = self.context(state)?;
        let mut delta = Changes::new();
        session.bounded_image(home, kind, raw, &mut delta);
        // The prefix recognizer is permissive for compatibility. A replay
        // additionally needs a structurally projected payload identity.
        let id = payload::first(
            &projection.value["payload"],
            &["call_id", "tool_call_id", "id"],
        );
        let verified = delta.keys().all(|call| call == id);
        self.record(session, delta, if verified { kind } else { "" }, None);
        Ok(true)
    }

    fn record(
        &mut self,
        session: Session,
        delta: Changes,
        kind: &str,
        mut item: Option<Operation>,
    ) {
        for (id, op) in delta {
            self.steps.push(Step::new(&session, kind, &op, item.take()));
            op.put(id, &mut self.changes);
        }
        self.pending = session.image_capture;
    }

    fn context(&mut self, state: &impl Serialize) -> Result<Session> {
        let mut context: Context = serde_json::from_value(serde_json::to_value(state)?)?;
        if let Some(s) = context.metadata.timestamp.take() {
            context.metadata.timestamp = time(&Value::String(s)).map(iso);
        }
        let mut session = Session::default();
        session.metadata = context.metadata;
        session.root_session_id = context.root_session_id;
        session.current_turn_id = context.current_turn_id;
        session.image_capture = std::mem::take(&mut self.pending);
        Ok(session)
    }
}

fn valid_evidence(value: &Value) -> bool {
    value.as_object().is_some_and(|map| {
        map.len() == 4
            && ["raw_identity", "source", "confidence", "version"]
                .iter()
                .all(|&name| value[name].is_string())
    })
}
