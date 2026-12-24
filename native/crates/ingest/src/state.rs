use crate::{
    counters::Usage,
    inventory::{Physical, Source},
};
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

pub use usage_probe::{event_time as timestamp, stamp as iso};

fn encode_time<S: serde::Serializer>(
    v: &Option<DateTime<Utc>>,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    v.map(iso).serialize(serializer)
}

pub fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

// SessionMetadata.source is Python's string form of the provenance object.
fn repr(v: &Value) -> String {
    match v {
        Value::String(s) => format!(
            "'{}'",
            s.replace('\\', "\\\\")
                .replace('\'', "\\'")
                .replace('\n', "\\n")
        ),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| format!("{}: {}", repr(&json!(k)), repr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Array(a) => format!("[{}]", a.iter().map(repr).collect::<Vec<_>>().join(", ")),
        Value::Bool(b) => if *b { "True" } else { "False" }.to_string(),
        Value::Null => "None".into(),
        _ => v.to_string(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct Boundary {
    pub thread_id: String,
    pub end_ordinal_exclusive: u64,
    pub end_byte_offset: u64,
}
impl Boundary {
    pub fn valid(&self) -> bool {
        !self.thread_id.is_empty() && self.end_ordinal_exclusive > 0
    }
    pub fn parse(v: &Value) -> Result<Option<Self>> {
        if v.is_null() {
            return Ok(None);
        }
        let reference = serde_json::from_value::<Self>(v.clone())
            .ok()
            .filter(Self::valid)
            .ok_or_else(|| anyhow::anyhow!("paginated_history_invalid_reference"))?;
        Ok(Some(reference))
    }
}
// An explicit null is part of the schema; a missing member can mean an
// older writer never tracked that evidence and cannot authorize a resume.
fn nullable<'de, D, T>(d: D) -> std::result::Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d)
}

#[derive(Clone, Default, Debug, PartialEq, Deserialize, Serialize)]
pub struct Metadata {
    pub session_id: String,
    #[serde(serialize_with = "encode_time")]
    pub timestamp: Option<DateTime<Utc>>,
    pub cwd: String,
    pub originator: String,
    pub source: String,
    pub cli_version: String,
    pub model_provider: String,
    pub forked_from_id: String,
    pub parent_thread_id: String,
    pub memory_mode: String,
    pub has_base_instructions: bool,
    pub git_repository_url: String,
    pub git_branch: String,
    pub git_commit_hash: String,
    pub is_subagent: bool,
    pub history_mode: String,
    #[serde(deserialize_with = "nullable")]
    pub history_base: Option<Boundary>,
    #[serde(deserialize_with = "nullable")]
    pub history_ordinal: Option<u64>,
    #[serde(deserialize_with = "nullable")]
    pub forked_from_ordinal_exclusive: Option<u64>,
}

fn ordinal(v: &Value) -> Result<Option<u64>> {
    ensure!(
        v.is_null() || v.as_u64().is_some(),
        "paginated_history_invalid_ordinal"
    );
    Ok(v.as_u64())
}

impl Metadata {
    pub fn parse(row: &Value, source: &Source) -> Result<Self> {
        let p = &row["payload"];
        let id = p["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(source.stem());
        let sub = &p["source"]["subagent"];
        let mut parent = "";
        if sub.is_object() {
            parent = sub["thread_spawn"]["parent_thread_id"]
                .as_str()
                .unwrap_or("")
                .trim();
            if parent.is_empty() {
                parent = p["parent_thread_id"].as_str().unwrap_or("").trim();
            }
            if parent.is_empty() && sub["other"] == "guardian" {
                let owner = p["session_id"].as_str().unwrap_or("").trim();
                if owner != id.trim() {
                    parent = owner;
                }
            }
        }
        Ok(Self {
            session_id: id.to_string(),
            timestamp: timestamp(&p["timestamp"]).or_else(|| timestamp(&row["timestamp"])),
            cwd: text(&p["cwd"]),
            originator: text(&p["originator"]),
            source: if p["source"].is_object() {
                repr(&p["source"])
            } else {
                text(&p["source"])
            },
            cli_version: text(&p["cli_version"]),
            model_provider: text(&p["model_provider"]),
            forked_from_id: text(&p["forked_from_id"]),
            parent_thread_id: parent.into(),
            memory_mode: text(&p["memory_mode"]),
            has_base_instructions: !p["base_instructions"].is_null(),
            git_repository_url: text(&p["git"]["repository_url"]),
            git_branch: text(&p["git"]["branch"]),
            git_commit_hash: text(&p["git"]["commit_hash"]),
            is_subagent: sub.is_object(),
            history_mode: text(&p["history_mode"]),
            history_base: Boundary::parse(&p["history_base"])?,
            history_ordinal: ordinal(&row["ordinal"])?,
            forked_from_ordinal_exclusive: ordinal(&p["forked_from_ordinal_exclusive"])?,
        })
    }
    pub fn identity(&self, id: Option<&Physical>) -> Result<(String, bool)> {
        if self.history_mode != "paginated" {
            ensure!(
                self.history_base.is_none(),
                "paginated_history_mode_mismatch"
            );
            ensure!(
                !self.session_id.starts_with("codex-usage:page:"),
                "reserved session identity"
            );
            return Ok((self.session_id.clone(), true));
        }
        let id = id
            .filter(|id| id.logical.eq_ignore_ascii_case(&self.session_id))
            .ok_or_else(|| anyhow::anyhow!("paginated_rollout_identity_unavailable"))?;
        ensure!(
            self.history_ordinal
                == Some(
                    self.history_base
                        .as_ref()
                        .map_or(0, |b| b.end_ordinal_exclusive)
                ),
            "paginated_history_metadata_ordinal_mismatch"
        );
        if id.logical != id.physical {
            return Ok((format!("codex-usage:page:{}", id.physical), false));
        }
        Ok((
            self.session_id.clone(),
            self.history_base.is_none() && self.forked_from_ordinal_exclusive != Some(0),
        ))
    }
}

#[derive(Default, Clone, Debug, Deserialize, Serialize)]
pub struct State {
    pub metadata: Metadata,
    #[serde(deserialize_with = "nullable")]
    pub root_metadata: Option<Metadata>,
    #[serde(deserialize_with = "nullable")]
    pub previous_usage: Option<Usage>,
    pub root_session_id: String,
    pub root_session_is_fork: bool,
    pub counted_root_fork_usage: bool,
    pub subagent_own_activity_started: bool,
    pub current_model: String,
    pub current_turn_id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub audio_turn_closed: bool,
    pub current_effort: String,
    pub current_mode: String,
    pub image_capture: Vec<Value>,
    pub speed_state: Value,
    pub row_drain: Value,
    pub history_baseline_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_opening_usage: Option<Usage>,
    #[serde(deserialize_with = "nullable")]
    pub history_boundary_digest: Option<String>,
    pub root_inline_replay_possible: bool,
    pub history_dependencies: Vec<Boundary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history_gap_ordinal: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rebound_ordinal: Option<u64>,
}
impl State {
    pub fn initial(source: &Source) -> Self {
        Self {
            metadata: Metadata {
                session_id: source.stem().to_string(),
                ..Default::default()
            },
            current_model: "unknown".into(),
            speed_state: json!({}),
            row_drain: json!({}),
            history_boundary_digest: Some(String::new()),
            root_inline_replay_possible: true,
            ..Default::default()
        }
    }
    pub fn root(&self) -> &Metadata {
        self.root_metadata.as_ref().unwrap_or(&self.metadata)
    }
    pub fn valid(&self, key: &str, id: Option<&Physical>) -> bool {
        let root = self.root();
        if self.root_metadata.is_some() && root.session_id != self.root_session_id {
            return false;
        }
        if self.root_session_is_fork != !root.forked_from_id.is_empty()
            || self
                .previous_usage
                .is_some_and(|c| c.array().iter().any(|n| *n < 0))
            || !self.row_drain.is_object()
            || !self.speed_state.is_object()
            || !matches!(root.identity(id),Ok((ref k,r)) if k==key && r==self.root_inline_replay_possible)
        {
            return false;
        }
        let mut seen = HashSet::new();
        if let Some(id) = id {
            seen.insert(id.physical.clone());
        }
        if self.history_dependencies.len() > 32
            || !self
                .history_dependencies
                .iter()
                .all(|r| r.valid() && seen.insert(r.thread_id.to_lowercase()))
            || self.history_dependencies.first() != root.history_base.as_ref()
        {
            return false;
        }
        let digest = self.history_boundary_digest.as_deref();
        if let Some(usage) = self.history_opening_usage
            && (!usage.consistent()
                || root.history_base.is_none()
                || self.history_gap_ordinal.is_some())
        {
            return false;
        }
        let Some(b) = &root.history_base else {
            return digest == Some("")
                && !self.history_baseline_pending
                && self.history_gap_ordinal.is_none()
                && self.rebound_ordinal.is_none();
        };
        if let Some(r) = self.rebound_ordinal
            && (r < self.history_gap_ordinal.unwrap_or(b.end_ordinal_exclusive)
                || self.previous_usage.is_none()
                || self.history_baseline_pending)
        {
            return false;
        }
        if let Some(g) = self.history_gap_ordinal {
            return digest.is_none()
                && g >= b.end_ordinal_exclusive
                && self.history_dependencies.len() == 1
                && !self.history_baseline_pending;
        }
        self.previous_usage.is_some()
            && digest.is_some_and(|d| d.len() == 64 && d.bytes().all(|c| c.is_ascii_hexdigit()))
    }
}
