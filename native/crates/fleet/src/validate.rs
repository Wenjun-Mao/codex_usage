//! Projection and import use the same allowlists. Never carry an arbitrary
//! nested object through a seemingly harmless scalar field.
use crate::wire::*;
use anyhow::{Context as _, Result, ensure};
use chrono::{DateTime, Datelike};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

fn stamp(s: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(s).is_ok()
        || chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f").is_ok()
        || chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
}

// Unlike metadata stamps, event text is read as RFC3339 after SQL has
// already filtered on timestamp_us. Both must select the same instant.
fn event_micros(s: &str) -> Option<i64> {
    // Chrono silently ignores fractional digits past nanoseconds. Bound
    // YYYY-MM-DDTHH:MM:SS.fffffffff followed by Z or a numeric offset.
    let max_len = if s.ends_with(['Z', 'z']) { 30 } else { 35 };
    if s.len() > max_len || !s.is_ascii() || !matches!(s.as_bytes().get(10), Some(b'T' | b't')) {
        return None;
    }
    let at = DateTime::parse_from_rfc3339(s).ok()?.to_utc();
    // Match probe::event_time, including truncation before the epoch.
    if !(1..=9999).contains(&at.year()) || at.timestamp_subsec_nanos() >= 1_000_000_000 {
        return None;
    }
    Some(at.timestamp_micros())
}

fn image_stamp(s: &str, micros: i64) -> bool {
    event_micros(s).is_some_and(|exact| {
        // Migrated operations can be exact; signals::images and the Python
        // writer use a binary64 seconds round trip. Never use a tolerance.
        micros == exact || micros == ((exact as f64 / 1e6) * 1e6) as i64
    })
}

fn safe(s: &str) -> bool {
    s.len() <= 1024 && !s.contains(['/', '\\', '@', '{', '}']) && !s.chars().any(char::is_control)
}
fn id(s: &str) -> bool {
    s.is_empty() || digest(s)
}
fn project(s: &str) -> bool {
    s.strip_prefix("remote-project:").is_some_and(digest)
}
fn aliases(s: &str) -> Result<bool> {
    Ok(serde_json::from_str::<Vec<String>>(s)?
        .iter()
        .all(|s| project(s)))
}
fn role(s: &str) -> bool {
    matches!(s, "root" | "subagent")
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Fact {
    record_index: i64,
    response_id: String,
    timestamp: String,
    pub task_id: String,
    turn_id: String,
    model: String,
    effort: String,
    cli_version: String,
    usage: [i64; 6],
    start_ms: Value,
    end_ms: Value,
    min_item_ms: Value,
    item_count: i64,
    reason: String,
    metric_version: i64,
    #[serde(flatten, skip_serializing)]
    extra: serde_json::Map<String, Value>,
}

fn timing(t: &mut Tables, exporting: bool) -> Result<()> {
    let mut groups = HashMap::new();
    let models: HashMap<_, _> = t.model.iter().map(|m| (m.0, m.1.as_str())).collect();
    let mut events = HashMap::with_capacity(t.usage.len());
    for row in &t.usage {
        ensure!(
            events.insert((row.0, row.1), row).is_none(),
            "duplicate event ordinal"
        );
    }
    for Speed(gid, index, response, micros, payload, signature, reason) in &mut t.speed {
        let mut fact: Fact = serde_json::from_str(payload)?;
        if exporting {
            fact.response_id = opaque(&fact.response_id);
            fact.task_id = opaque(&fact.task_id);
            fact.turn_id = opaque(&fact.turn_id);
            *payload = encode(&fact, false)?;
        } else {
            ensure!(fact.extra.is_empty(), "unexpected timing field");
        }
        ensure!(
            *index == fact.record_index
                && *response == fact.response_id
                && *reason == fact.reason
                && id(response)
                && id(&fact.task_id)
                && id(&fact.turn_id)
                && digest(signature)
                && stamp(&fact.timestamp)
                && safe(&fact.model)
                && safe(&fact.effort)
                && safe(&fact.cli_version)
                && safe(reason)
                && fact.usage.iter().all(|v| *v >= 0)
                && fact.item_count >= 0
                && fact.metric_version == 1
                && fact.start_ms.is_number()
                && fact.end_ms.is_number()
                && fact.min_item_ms.is_number(),
            "invalid timing evidence"
        );
        let e = events.get(&(*gid, *index)).context("unbound timing fact")?;
        // The collector intentionally retains excluded mismatch evidence.
        // Every other fact must still describe the trusted emitted ordinal.
        ensure!(
            *micros == e.3
                && (reason == "trusted_event_mismatch"
                    || (fact.timestamp == e.2
                        && fact.task_id == e.4
                        && fact.turn_id == e.5
                        && models.get(&e.6) == Some(&fact.model.as_str())
                        && fact.usage == [e.10, e.11, e.12, e.13, e.14, e.15])),
            "incorrect event attribution"
        );
        if !response.is_empty() {
            let key = (*gid, *index);
            let group = groups
                .entry(response.as_str())
                .or_insert((key, signature.as_str(), false));
            group.0 = group.0.min(key);
            group.2 |= group.1 != signature;
        }
    }
    for SpeedIdentity(response, gid, index, conflict) in &t.speed_identity {
        let (first, _, has_conflict) = groups
            .remove(response.as_str())
            .context("unbound timing identity")?;
        ensure!(
            first == (*gid, *index) && *conflict == i64::from(has_conflict),
            "inconsistent response group"
        );
    }
    ensure!(groups.is_empty(), "missing timing identity");
    for Recovery(_, offset, status, reason, _) in &t.speed_recovery {
        ensure!(
            *offset >= 0
                && matches!(status.as_str(), "pending" | "complete" | "unmeasurable")
                && safe(reason),
            "invalid recovery"
        );
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(transparent)]
struct Object(#[serde(deserialize_with = "unique")] std::collections::BTreeMap<String, Value>);

fn pick(value: Object, keys: &[&str], numeric: bool, exporting: bool) -> Result<Value> {
    let source = value.0;
    let mut selected = serde_json::Map::new();
    for key in keys {
        if let Some(v) = source.get(*key) {
            // The native writer uses null for unobserved token categories.
            // Project absence, never an observed zero, onto the strict wire.
            if exporting && numeric && v.is_null() {
                continue;
            }
            ensure!(
                if numeric {
                    v.as_i64().is_some_and(|v| v >= 0)
                } else {
                    v.as_str().is_some_and(safe)
                },
                "invalid image scalar"
            );
            selected.insert((*key).into(), v.clone());
        }
    }
    ensure!(
        exporting || source.len() == selected.len(),
        "unexpected image field"
    );
    Ok(Value::Object(selected))
}

fn images(t: &mut Tables, exporting: bool) -> Result<()> {
    for r in &mut t.image {
        ensure!(
            digest(&r.1)
                && image_stamp(&r.2, r.3)
                && digest(&r.4)
                && id(&r.5)
                && role(&r.6)
                && id(&r.7)
                && matches!(r.9.as_str(), "generate" | "edit_reference" | "unknown")
                && matches!(r.10.as_str(), "attempted" | "succeeded" | "failed")
                && r.11 >= 0
                && [&r.14, &r.15, &r.16, &r.17, &r.18].iter().all(|s| safe(s)),
            "invalid image event"
        );
        let raw: Vec<Object> = serde_json::from_str(&r.19)?;
        let mut evidence = Vec::with_capacity(raw.len());
        for item in raw {
            evidence.push(pick(
                item,
                &["raw_identity", "source", "confidence", "version"],
                false,
                exporting,
            )?);
        }
        // Older local rows can explicitly lack counters. Keep the image
        // without inventing zeros. The incoming wire still requires an object.
        let fields = if exporting && (r.20.is_empty() || r.20.trim() == "null") {
            Object(Default::default())
        } else {
            serde_json::from_str(&r.20)?
        };
        let usage = pick(
            fields,
            &[
                "text_input_tokens",
                "cached_text_input_tokens",
                "text_output_tokens",
                "image_input_tokens",
                "cached_image_input_tokens",
                "image_output_tokens",
                "total_tokens",
                "reference_count",
            ],
            true,
            exporting,
        )?;
        r.19 = encode(&evidence, true)?;
        r.20 = encode(&usage, true)?;
    }
    Ok(())
}

impl Export {
    pub fn validate(&mut self, exporting: bool) -> Result<()> {
        ensure!(
            self.version == 1 && self.revision >= 0,
            "invalid fleet version"
        );
        if let Some((at, state)) = &self.capture {
            ensure!(
                stamp(at) && (state == "success" || (exporting && state == "failed")),
                "invalid capture"
            );
        } else {
            ensure!(exporting, "missing completed capture");
        }
        self.image.check()?;
        let t = &mut self.tables;
        for Source(_, storage, size, seen, missing, stale) in &t.source {
            ensure!(
                matches!(storage.as_str(), "active" | "archived" | "other")
                    && *size >= 0
                    && stamp(seen)
                    && matches!(missing, 0 | 1)
                    && matches!(stale, 0 | 1),
                "invalid source"
            );
        }
        let missing: HashSet<_> = t.source.iter().filter(|s| s.4 == 1).map(|s| s.0).collect();
        let mut trusted = HashSet::new();
        for Generation(gid, sid, status, size, count, at, end) in &t.generation {
            ensure!(
                (status == "trusted" || (status == "staging" && missing.contains(sid)))
                    && *size >= 0
                    && *count >= 0
                    && stamp(at)
                    && end.as_deref().is_none_or(stamp),
                "invalid generation"
            );
            if status == "trusted" {
                trusted.insert(*gid);
            }
        }
        for Project(_, key, name, keys, _) in &t.project {
            ensure!(
                project(key) && label(name) == *name && aliases(keys)?,
                "invalid project"
            );
        }
        if let Some(audio) = &self.audio {
            audio.check()?;
            let projects: HashSet<_> = t.project.iter().map(|p| p.0).collect();
            ensure!(
                audio
                    .events
                    .iter()
                    .all(|r| trusted.contains(&r.0) && projects.contains(&r.5)),
                "invalid audio reference"
            );
        }
        for Model(_, name) in &t.model {
            ensure!(safe(name), "invalid model");
        }
        for Task(task, parent, kind, _, first, last) in &t.task {
            ensure!(
                digest(task) && id(parent) && role(kind) && stamp(first) && stamp(last),
                "invalid task"
            );
        }
        for Context(_, _, effort, mode, keys, _) in &t.context {
            ensure!(
                safe(effort) && safe(mode) && aliases(keys)?,
                "invalid context"
            );
        }
        for r in &t.usage {
            ensure!(
                trusted.contains(&r.0)
                    && event_micros(&r.2) == Some(r.3)
                    && digest(&r.4)
                    && id(&r.5)
                    && id(&r.8)
                    && role(&r.9)
                    && [r.10, r.11, r.12, r.13, r.14, r.15].iter().all(|n| *n >= 0),
                "invalid language evidence"
            );
        }
        ensure!(
            t.speed.iter().all(|r| trusted.contains(&r.0))
                && t.image.iter().all(|r| trusted.contains(&r.0))
                && t.speed_recovery.iter().all(|r| trusted.contains(&r.0)),
            "untrusted evidence"
        );
        timing(t, exporting)?;
        images(t, exporting)?;
        for Transition(owner, from, sl, to, tl, at, _, tasks) in &t.transition {
            ensure!(
                id(owner)
                    && project(from)
                    && project(to)
                    && label(sl) == *sl
                    && label(tl) == *tl
                    && stamp(at)
                    && serde_json::from_str::<Vec<String>>(tasks)?
                        .iter()
                        .all(|s| id(s)),
                "invalid transition"
            );
        }
        Ok(())
    }
}
