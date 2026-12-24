//! A single exec call can yield many independent image generations. Keep
//! the existing invocation identity for its first settlement, then account
//! for additional typed receipts even when there is no pending exec.
use super::{
    Changes, Operation, artifacts,
    payload::{truth, usage},
    replay_proof::digest,
};
use crate::session::Session;
use serde::{Deserialize, de::IgnoredAny};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

pub(super) const PREFIX: &str = "image-item:";

fn item_digest(task: &str, id: &str) -> String {
    digest(json!([task, id.to_ascii_lowercase()]))
}

// Deserialize only receipt fields. In particular, don't allocate result
// (often several MiB of base64), revisedPrompt, savedPath or input paths.
#[derive(Deserialize)]
pub(super) struct Envelope {
    pub timestamp: Value,
    pub payload: Completion,
}

#[derive(Deserialize)]
pub(super) struct Completion {
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default)]
    turn_id: Option<String>,
    item: Item,
}

#[derive(Deserialize)]
struct Item {
    #[serde(rename = "type")]
    ty: String,
    kind: String,
    id: String,
    status: String,
    #[serde(default)]
    failure: Value,
    #[serde(rename = "inputImages")]
    inputs: Option<Vec<IgnoredAny>>,
    #[serde(alias = "model_name")]
    model: Option<String>,
    quality: Option<String>,
    #[serde(default)]
    usage: Value,
}

impl Session {
    pub(super) fn image_extension(
        &mut self,
        home: &Path,
        p: &Completion,
        timestamp: &str,
        out: &mut Changes,
    ) {
        let item = &p.item;
        if !item.ty.eq_ignore_ascii_case("extension")
            || !item.kind.eq_ignore_ascii_case("image_gen.generation")
        {
            return;
        }
        let id = item.id.as_str();
        let name = format!("{id}.png");
        let task = &self.metadata.session_id;
        let turn = &self.current_turn_id;
        let owner = p.thread_id.as_deref().unwrap_or_default();
        let row_turn = p.turn_id.as_deref().unwrap_or_default();
        if (!owner.is_empty() && owner != task) || (!row_turn.is_empty() && row_turn != turn) {
            return;
        }
        let single = self.image_capture.len() == 1
            && self.image_capture[0].task_id == *task
            && self.image_capture[0].turn_id == *turn;
        let typed = !task.is_empty()
            && !turn.is_empty()
            && !timestamp.is_empty()
            && owner == task
            && row_turn == turn
            && artifacts::basename(&name);
        let status = item.status.to_ascii_lowercase();
        let failed =
            truth(&item.failure) || matches!(status.as_str(), "failed" | "failure" | "error");
        if !failed && !matches!(status.as_str(), "completed" | "succeeded") {
            return;
        }
        if !typed {
            // Older extensions without owner/turn fields can only settle a
            // single existing invocation. Never infer a standalone image.
            if single && (owner.is_empty() || row_turn.is_empty()) {
                let mut op = self.image_capture.pop().unwrap();
                op.result(
                    &json!({"error":item.failure,"status":item.status,"output":name}),
                    Some(home),
                );
                self.save_image(op, false, out);
            }
            return;
        }
        let hash = item_digest(task, id);
        let refs = item.inputs.as_deref().unwrap_or_default().len();
        let mut op = if single {
            self.image_capture.pop().unwrap()
        } else {
            let kind = if refs > 0 {
                "edit_reference"
            } else {
                "generate"
            };
            Operation::new(
                self,
                &format!("{PREFIX}{hash}"),
                timestamp,
                kind,
                &Value::Null,
            )
        };
        // Do not pass the extension body, prompt, referenced paths, savedPath
        // or image content into the generic result/artifact scanner.
        op.result(
            &json!({
                "status":if failed { "failed" } else { "completed" },
                "output":if failed { "" } else { &name },
                "output_count":i64::from(!failed),
                "model":item.model,
                "quality":item.quality,
                "usage":usage(&item.usage)
            }),
            Some(home),
        );
        op.usage["image_item_hash"] = json!(hash);
        op.usage["reference_count"] = json!(refs);
        self.save_image(op, false, out);
    }
}

impl Operation {
    /// A wrapper may return the generated basename before the typed item.
    /// Only an unambiguous single output can share that item's identity.
    pub(super) fn bind_single_output(&mut self, names: &BTreeSet<String>) {
        if self.output_count == 1
            && self.outcome == "succeeded"
            && names.len() == 1
            && !self.task_id.is_empty()
            && !self.turn_id.is_empty()
        {
            let name = names.first().unwrap().to_ascii_lowercase();
            if let Some(id) = name.strip_suffix(".png") {
                self.usage["image_item_hash"] = json!(item_digest(&self.task_id, id));
            }
        }
    }

    pub(super) fn is_item(&self) -> bool {
        self.tool_call_id
            .strip_prefix(PREFIX)
            .is_some_and(|s| s.len() == 64 && self.usage["image_item_hash"].as_str() == Some(s))
    }

    /// Re-delivery can use a later envelope timestamp. The first terminal
    /// receipt owns the date; ordinary invocation updates remain last-wins.
    pub(crate) fn put(self, id: String, out: &mut Changes) {
        if self.is_item() {
            out.entry(id).or_insert(self);
        } else {
            out.insert(id, self);
        }
    }

    /// Old wrappers had no item identity. Some also had a synthetic filename
    /// on failure. Permit only metadata enrichment and that count correction.
    pub(super) fn prior_extension(&self) -> Option<Self> {
        if self.tool_call_id.starts_with(PREFIX)
            || !self.usage["image_item_hash"]
                .as_str()
                .is_some_and(|s| s.len() == 64)
            || !matches!(self.outcome.as_str(), "succeeded" | "failed")
        {
            return None;
        }
        let mut prior = self.clone();
        let data = prior.usage.as_object_mut()?;
        data.remove("image_item_hash");
        data.remove("reference_count");
        prior.output_count = 1;
        Some(prior)
    }
}
