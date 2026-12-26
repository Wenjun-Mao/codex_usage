//! Only the typed completion carries Sound evidence. Never retain prompts,
//! scripts, voice identifiers, resource locations or download credentials.
use crate::{inventory::sha, state::timestamp};
use regex::bytes::Regex;
use serde::{Deserialize, Serialize, de::IgnoredAny};
use serde_json::Value;
use std::sync::LazyLock;

// This is only a cheap rejection test. Escaped strings still go through the
// typed decoder; neither matching text nor a filename proves a Sound call.
pub(super) fn possible(row: &[u8]) -> bool {
    row.len() <= 512 * 1024 && has_marker(row)
}

pub(super) fn has_marker(block: &[u8]) -> bool {
    static MARKER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"connector_openai_audiogen|\\u").unwrap());
    MARKER.is_match(block)
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(rename = "type")]
    kind: String,
    timestamp: Value,
    payload: Payload,
}
#[derive(Deserialize)]
struct Payload {
    #[serde(rename = "type")]
    kind: String,
    thread_id: String,
    turn_id: String,
    started_at_ms: Option<i64>,
    completed_at_ms: Option<i64>,
    item: Call,
}
#[derive(Deserialize)]
struct Call {
    #[serde(rename = "type")]
    kind: String,
    id: String,
    server: String,
    #[serde(rename = "connectorId")]
    connector: String,
    tool: String,
    status: String,
    arguments: Arguments,
    result: Option<Reply>,
    error: Option<IgnoredAny>,
    usage: Option<IgnoredAny>,
}
#[derive(Deserialize)]
struct Arguments {
    seconds: Option<f64>,
    task_id: Option<String>,
    retry_task_id: Option<String>,
    voice_id: Option<IgnoredAny>,
    source_state: Option<IgnoredAny>,
}
#[derive(Deserialize)]
struct Reply {
    #[serde(rename = "isError")]
    error: bool,
    #[serde(rename = "structuredContent")]
    structured: Option<IgnoredAny>,
    usage: Option<IgnoredAny>,
    content: Vec<Part>,
}
#[derive(Deserialize)]
struct Part {
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "mimeType")]
    mime: Option<String>,
    size: Option<i64>,
    text: Option<String>,
    usage: Option<IgnoredAny>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Generate,
    Extend,
    Lookup,
}
#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Outcome {
    Attempted,
    Succeeded,
    Failed,
    Unverified,
}

#[derive(Serialize, Deserialize, Debug)]
pub(super) struct Fact {
    pub call: String,
    pub owner: String,
    pub receipt: String,
    pub timestamp_us: i64,
    pub kind: Kind,
    pub outcome: Outcome,
    pub requested_ms: Option<i64>,
    pub elapsed_ms: Option<i64>,
    pub wav_bytes: Option<i64>,
    pub allow_estimate: bool,
}

fn digest(domain: &str, id: &str) -> String {
    sha(format!("codex-usage/sound/v1/{domain}\0{id}"))
}

fn receipt(text: &str) -> Option<&str> {
    let id = text.trim().strip_prefix("Task ID: ")?;
    ((12..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
    .then_some(id)
}

fn duration(seconds: f64) -> Option<i64> {
    let tenths = seconds * 10.;
    ((1.0..=1800.).contains(&tenths) && tenths.fract() == 0.).then_some(tenths as i64 * 100)
}

// A new provider may expose counters at a different level or inside resource
// metadata. Preserve the clip but suppress the scenario, including for zeroes.
// Only proven, otherwise estimable calls take this extra bounded parse.
fn accounting_present(row: &Value) -> bool {
    match row {
        Value::Array(items) => items.iter().any(accounting_present),
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            !value.is_null()
                && key != "arguments"
                && (matches!(
                    key.as_str(),
                    "usage"
                        | "billing"
                        | "metering"
                        | "token_usage"
                        | "tokenUsage"
                        | "audio_tokens"
                        | "audioTokens"
                        | "output_tokens"
                        | "outputTokens"
                        | "audio_output_tokens"
                        | "cost"
                        | "cost_usd"
                        | "credits"
                        | "credits_used"
                ) || accounting_present(value))
        }),
        _ => false,
    }
}

impl Fact {
    /// The turn is returned for immediate ownership validation, not stored.
    pub fn read(raw: &[u8], owner: &str) -> Option<(String, Self)> {
        // The connector returns links, never a media blob. Reject unexpectedly
        // large envelopes before decoding any variable-length part list.
        if raw.len() > 512 * 1024 || owner.is_empty() {
            return None;
        }
        let row = serde_json::from_slice::<Envelope>(raw).ok()?;
        let p = row.payload;
        let call = p.item;
        if row.kind != "event_msg"
            || p.kind != "item_completed"
            || p.thread_id != owner
            || p.turn_id.trim().is_empty()
            || call.kind != "McpToolCall"
            || call.server != "codex_apps"
            || call.connector != "connector_openai_audiogen"
            || call.id.trim().is_empty()
        {
            return None;
        }
        let kind = match call.tool.as_str() {
            "sound.generate_audio" => Kind::Generate,
            "sound.extend_audio" => Kind::Extend,
            "sound.get_audio_result" => Kind::Lookup,
            _ => return None,
        };
        let at = timestamp(&row.timestamp)?.timestamp_micros();
        if at <= 0 {
            return None;
        }
        let args = &call.arguments;
        let seconds_known = match kind {
            Kind::Generate => true,
            // Sound specifies NEW seconds, with exactly one continuation source.
            Kind::Extend => args.voice_id.is_some() != args.source_state.is_some(),
            Kind::Lookup => false,
        };
        let requested_ms = if seconds_known {
            args.seconds.and_then(duration)
        } else {
            None
        };
        let elapsed_ms = p
            .started_at_ms
            .zip(p.completed_at_ms)
            .filter(|(s, e)| *s > 0 && e >= s)
            .map(|(s, e)| e - s);
        let mut fact = Self {
            call: digest("call", &call.id),
            owner: digest("owner", owner),
            receipt: String::new(),
            timestamp_us: at,
            kind,
            outcome: Outcome::Unverified,
            requested_ms,
            elapsed_ms,
            wav_bytes: None,
            allow_estimate: false,
        };
        if call.error.is_some()
            || call.status == "failed"
            || call.result.as_ref().is_some_and(|r| r.error)
        {
            fact.outcome = Outcome::Failed;
        } else if call.status == "completed"
            && let Some(reply) = &call.result
        {
            fact.correlate(args, reply, call.usage.is_some());
            if fact.allow_estimate {
                fact.allow_estimate =
                    serde_json::from_slice(raw).is_ok_and(|value| !accounting_present(&value));
            }
        }
        if fact.kind == Kind::Lookup && fact.outcome != Outcome::Succeeded {
            return None;
        }
        Some((p.turn_id, fact))
    }

    fn correlate(&mut self, args: &Arguments, reply: &Reply, metered: bool) {
        let mut ids = reply
            .content
            .iter()
            .filter(|part| part.kind == "text")
            .filter_map(|part| receipt(part.text.as_deref()?));
        let Some(id) = ids.next() else { return };
        if ids.any(|other| other != id) {
            return;
        }
        let lookup = self.kind == Kind::Lookup;
        // Failed calls, unrelated lookups, and mismatched retry IDs must not
        // authorize a second charge or join to a different submission.
        if (lookup && args.task_id.as_deref() != Some(id))
            || args
                .retry_task_id
                .as_deref()
                .is_some_and(|other| other != id)
        {
            return;
        }
        self.receipt = digest("task", id);
        let mut waves = reply.content.iter().filter(|part| {
            part.kind == "resource_link" && part.mime.as_deref() == Some("audio/wav")
        });
        if let Some(wav) = waves.next() {
            if waves.next().is_some() || !wav.size.is_some_and(|n| n > 0) {
                return;
            }
            self.wav_bytes = wav.size;
            self.outcome = Outcome::Succeeded;
        } else if !reply.content.iter().any(|p| p.kind == "resource_link") {
            self.outcome = Outcome::Attempted;
        }
        // A receipt with additional machine-readable accounting must not
        // have a full output scenario stacked over it, even for a zero.
        self.allow_estimate = self.outcome != Outcome::Unverified
            && (lookup || self.requested_ms.is_some())
            && !metered
            && reply.usage.is_none()
            && reply.structured.is_none()
            && reply.content.iter().all(|part| {
                part.usage.is_none()
                    && (part.kind != "text" || part.text.as_deref().and_then(receipt).is_some())
            });
    }
}
