pub(crate) mod artifacts;
mod bounded;
pub(crate) mod coverage;
mod handoff;
mod payload;
mod publication;
mod replay;
mod replay_proof;
pub mod store;
use crate::encoding::{iso, text};
use crate::session::Session;
pub use handoff::ImageBatch;
use payload::*;
pub use publication::{VerifiedPrefix, verified_prefix};
pub use replay::ImageReplay;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Operation {
    pub tool_call_id: String,
    timestamp: String,
    task_id: String,
    root_task_id: String,
    usage_role: String,
    turn_id: String,
    project_key: String,
    project_label: String,
    kind: String,
    outcome: String,
    output_count: i64,
    output_width: Option<i64>,
    output_height: Option<i64>,
    output_format: String,
    quality: String,
    evidence: Vec<Value>,
    usage: Value,
}

pub type Changes = BTreeMap<String, Operation>;

impl Operation {
    fn new(session: &Session, call: &str, timestamp: &str, kind: &str, args: &Value) -> Self {
        let meta = &session.metadata;
        let (project_key, project_label) = meta.project();
        let task = &meta.session_id;
        let root = [&meta.parent_thread_id, &session.root_session_id, task]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or(task);
        let dim = dimensions(args);
        let timestamp = if !timestamp.is_empty() {
            timestamp.into()
        } else {
            meta.timestamp
                .clone()
                .unwrap_or_else(|| iso(chrono::Utc::now()))
        };
        Self {
            tool_call_id: call.into(),
            timestamp,
            task_id: task.clone(),
            root_task_id: root.clone(),
            usage_role: if meta.is_subagent { "subagent" } else { "root" }.into(),
            turn_id: session.current_turn_id.clone(),
            project_key,
            project_label,
            kind: kind.into(),
            outcome: "attempted".into(),
            output_count: 0,
            output_width: dim.map(|d| d.0),
            output_height: dim.map(|d| d.1),
            output_format: first(args, &["output_format", "format"]).into(),
            quality: field(args, "quality").into(),
            evidence: Vec::new(),
            usage: usage(&Value::Null),
        }
    }

    fn evidence(&mut self, model: &str, source: &str, confidence: &str, version: &str) {
        if model.is_empty() {
            return;
        }
        let item =
            json!({"raw_identity":model,"source":source,"confidence":confidence,"version":version});
        if !self.evidence.contains(&item) {
            self.evidence.push(item)
        }
    }

    fn inspect(&mut self, home: &Path, artifacts: &BTreeSet<String>) {
        let mut widths = BTreeSet::new();
        let mut heights = BTreeSet::new();
        for name in artifacts {
            if let Some(meta) = artifacts::inspect(home, &self.task_id, name) {
                widths.insert(meta.width);
                heights.insert(meta.height);
                self.output_format = "png".into();
                if let Some(v) = meta.version {
                    self.evidence("gpt-image", "signed_c2pa", "high", v)
                }
            }
        }
        if widths.len() == 1 {
            self.output_width = widths.pop_first()
        }
        if heights.len() == 1 {
            self.output_height = heights.pop_first()
        }
    }

    fn result(&mut self, p: &Value, home: Option<&Path>) {
        let names = artifacts::names(p);
        let mut combined = p.clone();
        let mut result = ["result", "response", "output"]
            .iter()
            .find_map(|&k| p[k].as_object().cloned());
        if result.is_none() {
            let output = if p["output"].is_string() {
                decoded(text(&p["output"]))
            } else {
                p["output"].clone()
            };
            if output.is_object() {
                result = output.as_object().cloned()
            } else if output.is_array() {
                let n = artifacts::names(&output).len();
                if n > 0 {
                    result = json!({"output_count":n,"status":"succeeded"})
                        .as_object()
                        .cloned()
                }
            }
        }
        let has_result = result.as_ref().is_some_and(|m| !m.is_empty());
        if let (Some(map), Some(result)) = (combined.as_object_mut(), result) {
            map.extend(result)
        }
        let c = &combined;
        self.evidence(field(c, "model"), "response_usage", "exact", "");
        if let Some(home) = home {
            self.inspect(home, &names)
        }
        if let Some((w, h)) = dimensions(c) {
            self.output_width = Some(w);
            self.output_height = Some(h)
        }
        let fmt = first(c, &["output_format", "format"]);
        if !fmt.is_empty() {
            self.output_format = fmt.into()
        }
        if !field(c, "quality").is_empty() {
            self.quality = field(c, "quality").into()
        }
        let observed = usage(&c["usage"]);
        if observed
            .as_object()
            .is_some_and(|o| o.values().any(|v| !v.is_null()))
        {
            self.usage = observed
        }
        let count = integer(c.get("output_count").unwrap_or(&c["n"]))
            .map(|n| n.max(0))
            .or_else(|| {
                ["data", "images"]
                    .iter()
                    .find_map(|&k| c[k].as_array().map(|a| a.len() as i64))
            })
            .or_else(|| (!names.is_empty()).then_some(names.len() as i64));
        if let Some(n) = count {
            self.output_count = n
        }
        if truth(&c["error"])
            || matches!(
                field(c, "status").to_ascii_lowercase().as_str(),
                "failed" | "failure" | "error"
            )
        {
            self.outcome = "failed".into()
        } else if has_result
            || !names.is_empty()
            || ["data", "images", "output_count", "usage", "error", "status"]
                .iter()
                .any(|k| c.get(k).is_some())
        {
            self.outcome = "succeeded".into()
        }
    }
}

impl Session {
    fn save_image(&mut self, op: Operation, pending: bool, out: &mut Changes) {
        let id = op.tool_call_id.clone();
        self.image_capture.retain(|item| item.tool_call_id != id);
        if pending {
            self.image_capture.push(op.clone())
        }
        out.insert(id, op);
    }

    pub fn image(&mut self, home: &Path, row: &Value, timestamp: &str, out: &mut Changes) {
        let p = &row["payload"];
        if row["type"] == "event_msg" && p["type"] == "item_completed" {
            let item = &p["item"];
            if self.image_capture.len() == 1
                && field(item, "type").eq_ignore_ascii_case("extension")
                && field(item, "kind").eq_ignore_ascii_case("image_gen.generation")
            {
                let mut op = self.image_capture.pop().unwrap();
                op.result(&json!({"error":item["failure"],"status":item["status"],"output":format!("{}.png",field(item,"id"))}),Some(home));
                self.save_image(op, false, out)
            }
            return;
        }
        if row["type"] != "response_item" {
            return;
        }
        let call = first(p, &["call_id", "tool_call_id", "id"]);
        if call.is_empty() {
            return;
        }
        if let Some(args) = arguments(p) {
            let kind = if has_inputs(&args) {
                "edit_reference"
            } else {
                "generate"
            };
            let mut op = Operation::new(self, call, timestamp, kind, &args);
            let model = field(&args, "model");
            op.evidence(
                if model.is_empty() {
                    field(p, "model")
                } else {
                    model
                },
                "tool_invocation",
                "high",
                "",
            );
            self.save_image(op, true, out)
        } else if let Some(mut op) = self
            .image_capture
            .iter()
            .find(|op| op.tool_call_id == call)
            .cloned()
        {
            op.result(p, Some(home));
            let pending = op.outcome == "attempted";
            self.save_image(op, pending, out)
        } else {
            let ty = field(p, "type").to_ascii_lowercase();
            if !ty.contains("image") || !ty.contains("generation") {
                return;
            }
            let kind = match first(p, &["operation", "kind"])
                .to_ascii_lowercase()
                .as_str()
            {
                "edit" | "edit_reference" | "variation" => "edit_reference",
                _ if has_inputs(p) => "edit_reference",
                "" | "generate" | "generation" => "generate",
                _ => "unknown",
            };
            let mut op = Operation::new(self, call, timestamp, kind, p);
            op.evidence(field(p, "model"), "response_usage", "exact", "");
            op.result(p, None);
            self.save_image(op, false, out)
        }
    }
}
