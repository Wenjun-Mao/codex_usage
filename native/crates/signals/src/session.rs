use crate::{
    encoding::{iso, text, time},
    images::{Changes, Operation},
    opening::Opening,
    projection::Projection,
    timing::{Evidence, KEYS, Record, Timing, Usage, counts},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Default, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Metadata {
    pub session_id: String,
    pub timestamp: Option<String>,
    pub parent_thread_id: String,
    pub is_subagent: bool,
    cli_version: String,
    cwd: String,
    git_repository_url: String,
    forked_from_id: String,
    history_base: Option<Value>,
}

fn repository(raw: &str) -> String {
    let raw = raw.trim().replace('\\', "/");
    let key = if let Ok(url) = url::Url::parse(&raw) {
        let Some(host) = url.host_str() else {
            return String::new();
        };
        format!("https://{host}/{}", url.path().trim_start_matches('/'))
    } else if let Some((host, path)) = raw.split_once('@').and_then(|(_, s)| s.split_once(':')) {
        format!("https://{host}/{path}")
    } else if raw.contains('@') {
        return String::new();
    } else {
        raw
    };
    let key = key.trim_end_matches('/').to_lowercase();
    key.strip_suffix(".git").unwrap_or(&key).into()
}

impl Metadata {
    pub fn project(&self) -> (String, String) {
        let repo = repository(&self.git_repository_url);
        let mut raw = if repo.is_empty() {
            self.cwd.replace('\\', "/")
        } else {
            repo
        };
        raw.truncate(raw.trim_end_matches('/').len());
        if raw.is_empty() {
            return (self.session_id.clone(), self.session_id.clone());
        }
        (
            raw.to_lowercase(),
            raw.rsplit('/').next().unwrap().to_owned(),
        )
    }
    fn parse(row: &Value, stem: &str) -> Self {
        let p = &row["payload"];
        let sub = &p["source"]["subagent"];
        let mut parent = String::new();
        let task = p["id"].as_str().filter(|s| !s.is_empty()).unwrap_or(stem);
        if sub.is_object() {
            parent = text(&sub["thread_spawn"]["parent_thread_id"]).trim().into();
            if parent.is_empty() {
                parent = text(&p["parent_thread_id"]).trim().into()
            }
            if parent.is_empty() && sub["other"] == "guardian" && p["session_id"] != task {
                parent = text(&p["session_id"]).trim().into()
            }
        }
        Self {
            session_id: task.into(),
            timestamp: time(&p["timestamp"])
                .or_else(|| time(&row["timestamp"]))
                .map(iso),
            parent_thread_id: parent,
            is_subagent: sub.is_object(),
            cli_version: text(&p["cli_version"]).into(),
            cwd: text(&p["cwd"]).into(),
            git_repository_url: repository(text(&p["git"]["repository_url"])),
            forked_from_id: text(&p["forked_from_id"]).into(),
            history_base: p["history_base"].as_object().map(|m| {
                json!({
                    "end_ordinal_exclusive":m.get("end_ordinal_exclusive"),
                    "end_byte_offset":m.get("end_byte_offset"),
                    "rollout_id":m.get("rollout_id"),
                    "thread_id":m.get("thread_id")
                })
            }),
        }
    }
}

#[derive(Default, Debug, Serialize, Deserialize)]
pub struct Drain {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection: Option<Projection>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub relevance: String,
}

#[derive(Default, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Session {
    pub metadata: Metadata,
    root_metadata: Option<Metadata>,
    pub root_session_id: String,
    root_session_is_fork: bool,
    root_inline_replay_possible: bool,
    subagent_own_activity_started: bool,
    pub current_model: String,
    pub current_turn_id: String,
    current_effort: String,
    pub previous_usage: Option<Value>,
    pub image_capture: Vec<Operation>,
    pub speed_state: Timing,
    pub row_drain: Drain,
    pub history_dependencies: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history_gap_ordinal: Option<u64>,
    pub history_boundary_digest: Option<String>,
    history_baseline_pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    awaiting_page: Option<u64>,
}

#[derive(Default)]
pub struct Output {
    pub speed: Evidence,
    pub images: Changes,
    pub headers: usize,
}

pub struct Context {
    pub home: PathBuf,
    pub stem: String,
    pub images: bool,
    pub opening: Opening,
    pub first: Option<(String, Usage)>,
}

impl Session {
    pub fn initial(stem: &str) -> Self {
        Self {
            metadata: Metadata {
                session_id: stem.into(),
                ..Default::default()
            },
            current_model: "unknown".into(),
            root_inline_replay_possible: true,
            history_boundary_digest: Some(String::new()),
            ..Default::default()
        }
    }
    pub fn restore(s: &str) -> Option<Self> {
        let mut v: Value = serde_json::from_str(s).ok()?;
        let timing = Timing::restore(v.get("speed_state").unwrap_or(&Value::Null));
        v.as_object_mut()?.remove("speed_state");
        let mut state = serde_json::from_value::<Self>(v).ok()?;
        state.speed_state = timing;
        Some(state)
    }
    pub fn task(&self) -> &str {
        self.root_metadata
            .as_ref()
            .unwrap_or(&self.metadata)
            .session_id
            .as_str()
    }
    pub fn malformed(&mut self) {
        self.speed_state.dirty("incomplete_response_boundary");
        if self.history_gap_ordinal.is_some() {
            self.previous_usage = None
        }
    }
    pub fn projected(&mut self, projection: Projection, out: &mut Output) {
        let v = &projection.value;
        if v["type"] != "response_item" || !v["payload"]["type"].is_string() {
            self.speed_state.dirty("incomplete_response_boundary");
            return;
        }
        self.speed_state.observe(
            v,
            &self.current_model,
            &self.current_turn_id,
            &mut out.speed,
        );
        if !projection.complete() {
            self.speed_state.dirty("incomplete_output_projection")
        }
    }

    pub fn observe(&mut self, row: &Value, ctx: &Context, index: &mut i64, out: &mut Output) {
        let p = &row["payload"];
        let outer = text(&row["type"]);
        let kind = text(&p["type"]);
        self.speed_state.observe(
            row,
            &self.current_model,
            &self.current_turn_id,
            &mut out.speed,
        );
        match outer {
            "session_meta" => {
                out.headers += 1;
                self.metadata = Metadata::parse(row, &ctx.stem);
                if self.root_metadata.is_none() {
                    self.root_metadata = Some(Metadata::parse(row, &ctx.stem));
                    self.root_session_id = self.metadata.session_id.clone();
                    self.root_session_is_fork = !self.metadata.forked_from_id.is_empty();
                    self.root_inline_replay_possible = p["history_mode"] != "paginated"
                        || (p["history_base"].is_null() && p["forked_from_ordinal_exclusive"] != 0);
                    self.subagent_own_activity_started = !(self.metadata.is_subagent
                        && self.root_session_is_fork
                        && self.root_inline_replay_possible);
                    if let Some(base) = &self.metadata.history_base {
                        self.history_dependencies.push(base.clone());
                        let ord = base["end_ordinal_exclusive"].as_u64();
                        if ctx.opening.gap() {
                            self.history_gap_ordinal = ord;
                            self.history_boundary_digest = None
                        } else if let Opening::Verified(seed) = &ctx.opening {
                            self.previous_usage = Some(seed.usage.clone());
                            self.history_boundary_digest = Some(seed.digest.clone());
                        } else {
                            self.awaiting_page = ord
                        }
                    }
                }
            }
            "inter_agent_communication_metadata" => self.subagent_own_activity_started = true,
            "turn_context" | "event_msg" if outer == "turn_context" || kind == "task_started" => {
                if !text(&p["turn_id"]).is_empty() {
                    self.current_turn_id = text(&p["turn_id"]).into()
                }
                if outer == "turn_context" {
                    let settings = &p["collaboration_mode"]["settings"];
                    let model = [&p["model"], &settings["model"]]
                        .into_iter()
                        .map(text)
                        .find(|s| !s.is_empty());
                    let effort = [&p["effort"], &settings["reasoning_effort"]]
                        .into_iter()
                        .map(text)
                        .find(|s| !s.is_empty());
                    if let Some(s) = model {
                        self.current_model = s.into()
                    }
                    if let Some(s) = effort {
                        self.current_effort = s.into()
                    }
                }
            }
            "event_msg" if kind == "token_count" && p["info"].is_object() => {
                self.counter(row, ctx, index, out)
            }
            "response_item" | "event_msg" if ctx.images => self.image(
                &ctx.home,
                row,
                &time(&row["timestamp"]).map(iso).unwrap_or_default(),
                &mut out.images,
            ),
            _ => {}
        }
    }

    fn counter(&mut self, row: &Value, ctx: &Context, index: &mut i64, out: &mut Output) {
        let mut timing = self
            .speed_state
            .take_count(&self.current_turn_id, &self.current_model);
        let raw = &row["payload"]["info"]["total_token_usage"];
        if raw.is_null() {
            return;
        }
        let timestamp = time(&row["timestamp"]).map(iso);
        let previous = self.previous_usage.as_ref().and_then(counts);
        let Some(current) = counts(raw) else {
            self.malformed();
            return;
        };
        let before = previous.unwrap_or_default();
        let decreased = (0..5).any(|i| current[i] < before[i]);
        let mut delta = std::array::from_fn(|i| (current[i] - before[i]).max(0));
        if let Some(last) = self.history_gap_ordinal {
            let Some(ord) = row["ordinal"].as_u64().filter(|&n| n > last) else {
                self.malformed();
                return;
            };
            self.history_gap_ordinal = Some(ord);
            if !["input_tokens", "output_tokens", "total_tokens"]
                .iter()
                .all(|k| raw.get(k).is_some())
                || current[0].checked_add(current[3]) != Some(current[5])
                || current[1] > current[0] - current[2]
                || current[4] > current[3]
            {
                self.malformed();
                return;
            }
        }
        self.previous_usage = Some(Value::Object(
            KEYS.iter()
                .zip(current)
                .map(|(k, n)| (k.to_string(), json!(n)))
                .collect(),
        ));
        if self.history_gap_ordinal.is_some()
            && (decreased || current[5] < before[5] || previous.is_none() || timestamp.is_none())
        {
            self.speed_state.dirty("incomplete_response_boundary");
            return;
        }
        if self.awaiting_page.is_some() {
            // A verified opening counter is external to this rollout. Use
            // the first trusted emitted delta, never the inherited total.
            let Some((at, usage)) = &ctx.first else {
                return;
            };
            if timestamp.as_ref() != Some(at) {
                return;
            }
            self.awaiting_page = None;
            delta = *usage;
        }
        if delta[5] == 0 {
            return;
        }
        if decreased {
            timing.dirty("nonmonotonic_usage")
        }
        if self.root_session_is_fork
            && self.root_inline_replay_possible
            && (!self.subagent_own_activity_started
                || self.metadata.session_id != self.root_session_id
                || previous.is_none())
        {
            return;
        }
        let Some(at) = timestamp.or_else(|| self.metadata.timestamp.clone()) else {
            return;
        };
        timing.finish(
            row,
            &Record {
                index: *index,
                timestamp: &at,
                task: &self.metadata.session_id,
                turn: &self.current_turn_id,
                model: &self.current_model,
                effort: &self.current_effort,
                version: &self.metadata.cli_version,
                usage: delta,
            },
            &mut out.speed,
        );
        *index += 1;
    }
}
