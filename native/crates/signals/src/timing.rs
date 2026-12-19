use crate::encoding::{millis, text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

pub const KEYS: [&str; 6] = [
    "input_tokens",
    "cached_input_tokens",
    "cache_write_input_tokens",
    "output_tokens",
    "reasoning_output_tokens",
    "total_tokens",
];
pub type Usage = [i64; 6];

pub fn counts(v: &Value) -> Option<Usage> {
    let obj = v.as_object()?;
    let mut fields = [0; 6];
    for (i, k) in KEYS.iter().enumerate() {
        if let Some(value) = obj.get(*k) {
            fields[i] = value.as_i64().filter(|&x| x >= 0)?
        }
    }
    Some(fields)
}

fn identity(s: &str) -> String {
    if s.chars().count() > 256 {
        String::new()
    } else {
        s.into()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Pending {
    id: String,
    turn: String,
    model: String,
    usage: Option<Usage>,
    at: Option<f64>,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Item(String, Option<f64>, Option<f64>, String, String);

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Timing {
    version: i32,
    safe: bool,
    turn: String,
    model: String,
    items: Vec<Item>,
    last_at: Option<f64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_start: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_end: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending: Option<Pending>,
}

#[derive(Default)]
pub struct Evidence {
    pub facts: Vec<Value>,
    pub tools: Vec<(f64, f64)>,
    pub uncertain: HashSet<String>,
}

impl Timing {
    pub fn restore(value: &Value) -> Self {
        if value["version"] == 1
            && let Ok(state) = serde_json::from_value::<Self>(value.clone())
            && state.items.len() <= 128
        {
            return state;
        }
        Self::default()
    }

    pub fn boundary(turn: &str, model: &str, at: Option<f64>) -> Self {
        Self {
            version: 1,
            safe: true,
            turn: identity(turn),
            model: identity(model),
            last_at: at,
            ..Self::default()
        }
    }

    pub fn dirty(&mut self, reason: &str) {
        self.reason = reason.into()
    }

    fn uncertain(&mut self, turn: &str, out: &mut Evidence) {
        let turn = identity(turn);
        if turn.is_empty() || turn == self.turn {
            self.dirty("missing_tool_interval")
        }
        if !turn.is_empty() {
            out.uncertain.insert(turn);
        }
    }

    fn item(&mut self, p: &Value, turn: &str, at: Option<f64>, out: &mut Evidence) {
        let k = text(&p["item"]["type"]);
        let start = millis(&p["started_at_ms"]);
        let end = millis(&p["completed_at_ms"]);
        match k {
            "Reasoning" | "AgentMessage" => {
                if self.pending.is_some() {
                    self.dirty("generation_after_response_record")
                }
                if self.items.len() >= 128 {
                    self.dirty("timing_state_limit")
                } else {
                    self.items.push(Item(
                        identity(text(&p["turn_id"])),
                        start,
                        end,
                        k.into(),
                        identity(text(&p["item"]["id"])),
                    ))
                }
            }
            "Plan" | "UserMessage" | "HookPrompt" | "SubAgentActivity" | "EnteredReviewMode"
            | "ExitedReviewMode" => {}
            "FunctionCallOutput" if at.is_some() => {
                if let Some(t) = at {
                    out.tools.push((t, t))
                }
            }
            _ => {
                if let Some((s, e)) = start.zip(end).filter(|(a, b)| b >= a) {
                    out.tools.push((s, e))
                } else {
                    self.uncertain(turn, out)
                }
            }
        }
    }

    pub fn observe(&mut self, row: &Value, model: &str, turn: &str, out: &mut Evidence) {
        let outer = text(&row["type"]);
        if outer == "session_meta" {
            *self = Self::default();
            return;
        }
        let p = &row["payload"];
        if !p.is_object() {
            return;
        }
        let kind = text(&p["type"]);
        let at = millis(&row["timestamp"]);
        let reversed = at.zip(self.last_at).is_some_and(|(a, b)| a < b);
        if reversed {
            self.dirty("reversed_timestamp_order")
        }
        // The matched count must supply its own timestamp. A timestamp on
        // the preceding response record is not evidence of the count time.
        if at.is_some() || kind == "token_count" && p["info"].is_object() {
            self.last_at = at
        }
        let pturn = p["turn_id"]
            .as_str()
            .filter(|x| !x.is_empty())
            .unwrap_or(turn);
        if outer == "turn_context" || kind == "task_started" {
            *self = Self::boundary(
                pturn,
                p["model"]
                    .as_str()
                    .filter(|x| !x.is_empty())
                    .unwrap_or(model),
                at,
            );
            if reversed {
                self.safe = false;
                self.dirty("reversed_timestamp_order")
            }
            return;
        }
        if matches!(kind, "task_complete" | "turn_aborted" | "task_aborted") {
            *self = Self::default();
            return;
        }
        if kind == "item_completed" {
            self.item(p, pturn, at, out)
        }
        if outer == "response_item" {
            if matches!(kind, "reasoning" | "function_call" | "custom_tool_call")
                || (kind == "message" && p["role"] == "assistant")
            {
                let meta = &p["internal_chat_message_metadata_passthrough"];
                let id = &meta["turn_id"];
                if !(meta.is_null() || meta.is_object())
                    || (!id.is_null() && identity(text(id)).is_empty())
                {
                    self.dirty("invalid_output_metadata")
                }
                if let Some(t) = at.filter(|_| text(id).is_empty() || id == &self.turn) {
                    self.output_start = Some(self.output_start.unwrap_or(t).min(t));
                    self.output_end = Some(self.output_end.unwrap_or(t).max(t));
                } else {
                    self.dirty("mixed_or_missing_output_timestamp")
                }
                if self.pending.is_some() {
                    self.dirty("generation_after_response_record")
                }
            } else if matches!(kind, "function_call_output" | "custom_tool_call_output") {
                if let Some(t) = at {
                    out.tools.push((t, t))
                } else {
                    self.uncertain(pturn, out)
                }
            }
        }
        if outer == "token_usage_record" {
            if self.pending.is_some() {
                self.dirty("ambiguous_response_records")
            }
            self.pending = Some(Pending {
                id: identity(text(&p["response_id"])),
                turn: identity(text(&p["turn_id"])),
                model: identity(text(&p["model"])),
                usage: counts(&p["usage"]),
                at,
            })
        }
        if kind == "token_count" && !p["info"].is_object() {
            self.dirty("malformed_token_count")
        }
    }

    pub fn take_count(&mut self, turn: &str, model: &str) -> Self {
        std::mem::replace(self, Self::boundary(turn, model, self.last_at))
    }

    pub fn finish(self, row: &Value, record: &Record, out: &mut Evidence) {
        let mut ranges: Vec<_> = self.items.iter().filter_map(|i| i.1.zip(i.2)).collect();
        ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
        let start = ranges.first().map(|i| i.0);
        let end = ranges
            .iter()
            .map(|i| i.1)
            .chain(self.output_end)
            .reduce(f64::max);
        let floor = ranges
            .iter()
            .map(|i| (i.1 - i.0).max(-f64::MAX))
            .reduce(f64::min);
        let reason = self.reason_for(
            record,
            counts(&row["payload"]["info"]["last_token_usage"]),
            &ranges,
            end.unwrap_or_default(),
            floor.unwrap_or_default(),
        );
        out.facts.push(json!({
            "record_index":record.index,"response_id":self.pending.as_ref().map_or("",|p|&p.id),
            "timestamp":record.timestamp, "task_id":record.task, "turn_id":record.turn, "model":record.model,
            "effort":record.effort, "cli_version":record.version, "usage":record.usage,
            "start_ms":start.map_or(json!(0),Value::from),
            "end_ms":end.filter(|&x| x>0.0 || self.output_end.is_some()).map_or(json!(0),Value::from),
            "min_item_ms":floor.map_or(json!(0),Value::from),
            "item_count":self.items.len(),"reason":reason,"metric_version":1
        }))
    }

    fn reason_for(
        &self,
        r: &Record,
        last: Option<Usage>,
        ranges: &[(f64, f64)],
        end: f64,
        floor: f64,
    ) -> &str {
        if !self.reason.is_empty() {
            return &self.reason;
        }
        let Some(p) = self.pending.as_ref().filter(|_| self.safe) else {
            return "incomplete_response_boundary";
        };
        let u = r.usage;
        if p.id.is_empty() {
            return "missing_response_id";
        }
        if p.usage != Some(u) || last != Some(u) {
            return "token_fields_mismatch";
        }
        if u[4] > u[3] || u[0].checked_add(u[3]) != Some(u[5]) {
            return "invalid_usage_relationship";
        }
        if r.turn.is_empty() || p.turn != r.turn || self.turn != r.turn {
            return "turn_mismatch";
        }
        if self.model != r.model
            || r.model == "unknown"
            || (!p.model.is_empty() && p.model != r.model)
        {
            return "model_mismatch";
        }
        if ranges.is_empty()
            || ranges.len() != self.items.len()
            || self.items.iter().any(|i| i.0 != r.turn)
        {
            return "missing_or_mixed_timed_items";
        }
        if floor < 0.0 {
            return "negative_item_duration";
        }
        if floor == 0.0 {
            return "collapsed_item_duration";
        }
        if floor < 10.0 {
            return "sub_resolution_item_duration";
        }
        let mut ids = HashSet::new();
        if self
            .items
            .iter()
            .any(|i| !i.4.is_empty() && !ids.insert(&i.4))
        {
            return "duplicate_item_identity";
        }
        if ranges.windows(2).any(|w| w[0].1 > w[1].0) {
            return "overlapping_model_intervals";
        }
        if u[4] > 0 && !self.items.iter().any(|i| i.3 == "Reasoning") {
            return "missing_reasoning_interval";
        }
        let start = ranges[0].0;
        if !p
            .at
            .zip(self.last_at)
            .is_some_and(|(a, b)| start < end && end <= a && a <= b)
            || self.output_start.is_some_and(|s| s < start)
        {
            return "impossible_timestamp_order";
        }
        if u[3] == 0 { "no_output" } else { "" }
    }
}

pub struct Record<'a> {
    pub index: i64,
    pub timestamp: &'a str,
    pub task: &'a str,
    pub turn: &'a str,
    pub model: &'a str,
    pub effort: &'a str,
    pub version: &'a str,
    pub usage: Usage,
}
