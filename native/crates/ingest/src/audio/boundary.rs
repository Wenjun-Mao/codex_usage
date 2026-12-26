//! Match a legacy completion to an open turn, even when the opener falls in
//! an earlier read. Only opaque, project-verified projections can be deferred.
use super::receipt::Fact;
use crate::inventory::sha;
use regex::bytes::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[derive(Serialize, Deserialize)]
pub(super) struct Pending {
    turn_hash: String,
    #[serde(default)]
    pub fragments_checked: bool,
    pub fact: Fact,
    pub project: i64,
}

impl Pending {
    pub fn new(turn: &str, fact: Fact, project: i64) -> Self {
        Self {
            turn_hash: key(turn),
            fragments_checked: true,
            fact,
            project,
        }
    }

    pub fn matches(&self, turn: &str) -> bool {
        self.turn_hash == key(turn)
    }
}

fn key(turn: &str) -> String {
    sha(format!("codex-usage/sound/v1/turn\0{turn}"))
}

#[derive(Default)]
pub(super) enum Anchor {
    #[default]
    Unknown,
    Closed,
    Open(String),
}

#[derive(Deserialize)]
struct Row<'a> {
    #[serde(rename = "type", borrow)]
    kind: std::borrow::Cow<'a, str>,
    payload: Payload,
}

#[derive(Deserialize)]
struct Payload {
    #[serde(rename = "type")]
    kind: Option<String>,
    turn_id: Option<String>,
}

impl Anchor {
    pub fn observe(&mut self, row: &[u8], complete: bool) {
        static MARKERS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"session_meta|turn_context|task_started|task_complete|task_aborted|turn_aborted|\\u"
        ).unwrap()
        });
        if !MARKERS.is_match(row) {
            return;
        }
        // A potential boundary longer than the overlap cannot prove that
        // an earlier turn is still open. Marker-free fragments are inert.
        if !complete {
            *self = Self::Closed;
            return;
        }
        let Ok(row) = serde_json::from_slice::<Row>(row) else {
            *self = Self::Closed;
            return;
        };
        let p = row.payload;
        match (row.kind.as_ref(), p.kind.as_deref()) {
            ("session_meta", _)
            | ("event_msg", Some("task_complete" | "task_aborted" | "turn_aborted")) => {
                *self = Self::Closed
            }
            ("turn_context", _) | ("event_msg", Some("task_started")) => {
                *self = p
                    .turn_id
                    .filter(|t| !t.is_empty())
                    .map_or(Self::Closed, Self::Open);
            }
            _ => {}
        }
    }

    pub fn matches(&self, turn: &str) -> Option<bool> {
        match self {
            Self::Open(t) => Some(t == turn),
            Self::Closed => Some(false),
            Self::Unknown => None,
        }
    }
}
