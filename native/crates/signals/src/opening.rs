//! A newly restored continuation can begin with repeated zero-delta
//! snapshots, even at the timestamp of the first actual response.
use crate::{
    session::Session,
    source::Source,
    timing::{KEYS, counts},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(PartialEq)]
pub enum Opening {
    Legacy,
    Gap,
    Verified(Seed),
    Invalid,
}

#[derive(PartialEq)]
pub struct Seed {
    task: String,
    base: Value,
    pub digest: String,
    pub usage: Value,
}

impl Opening {
    pub fn verified(task: &str, digest: &str, base: Value, usage: Value) -> Self {
        if task.is_empty()
            || digest.len() != 64
            || !digest.bytes().all(|b| b.is_ascii_hexdigit())
            || base["thread_id"].as_str().is_none_or(str::is_empty)
            || !base["end_byte_offset"].is_u64()
            || base["end_ordinal_exclusive"]
                .as_u64()
                .is_none_or(|n| n == 0)
            || !usage
                .as_object()
                .is_some_and(|m| m.len() == 6 && KEYS.iter().all(|k| m.contains_key(*k)))
            || !counts(&usage).is_some_and(|c| {
                c[0].checked_add(c[3]) == Some(c[5]) && c[1] <= c[0] - c[2] && c[4] <= c[3]
            })
        {
            return Self::Invalid;
        }
        Self::Verified(Seed {
            task: task.into(),
            base,
            digest: digest.into(),
            usage,
        })
    }

    pub fn gap(&self) -> bool {
        matches!(self, Self::Gap)
    }

    pub fn check(&self, session: &Session) -> Result<()> {
        ensure!(!matches!(self, Self::Invalid), "unverifiable opening");
        if let Self::Verified(seed) = self {
            let first = session.history_dependencies.first();
            ensure!(
                session.task() == seed.task
                    && session.history_gap_ordinal.is_none()
                    && session.history_boundary_digest.as_ref() == Some(&seed.digest)
                    && first.is_some_and(|b| [
                        "thread_id",
                        "end_byte_offset",
                        "end_ordinal_exclusive"
                    ]
                    .iter()
                    .all(|k| b[k] == seed.base[k])),
                "timing source opening changed"
            );
        }
        Ok(())
    }
}

pub fn load(db: &Connection, s: &Source) -> Result<Opening> {
    let row = db.prepare_cached(
        "SELECT p.state_json,p.session_id, m.value,
          coalesce(p.byte_offset=?2 AND p.next_record_index=?3 AND p.head_sha256=?4
            AND p.boundary_sha256=?5 AND p.source_device=?6 AND p.source_inode=?7,0)
         FROM parser_checkpoints p LEFT JOIN schema_meta m ON m.key='native-language-v1:'||p.file_key
         WHERE p.file_key=?1")?
        .query_row(params![s.key,s.size as i64,s.records,s.head,s.boundary,s.device.to_string(),
            s.inode.to_string()],|r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?,
                r.get::<_,Option<String>>(2)?,r.get::<_,bool>(3)?))).optional()?;
    let Some((raw, task, receipt, bound)) = row else {
        return Ok(Opening::Legacy);
    };
    let Ok(state) = serde_json::from_str::<Value>(&raw) else {
        return Ok(Opening::Invalid);
    };
    let usage = &state["history_opening_usage"];
    if usage.is_null() {
        return Ok(if state["history_gap_ordinal"].is_u64() {
            Opening::Gap
        } else {
            Opening::Legacy
        });
    }
    // The optional counter is authoritative only as part of the native
    // language writer's current, guarded parser state. Never fall back to
    // timestamp guessing when a claimed receipt is invalid.
    let proof = receipt
        .and_then(|r| serde_json::from_str::<Value>(&r).ok())
        .unwrap_or_default();
    let base = &state["root_metadata"]["history_base"];
    let digest = state["history_boundary_digest"]
        .as_str()
        .unwrap_or_default();
    if !bound
        || proof["generation"] != s.generation
        || proof["offset"] != s.size
        || proof["state_digest"] != hex::encode(Sha256::digest(raw.as_bytes()))
        || task.is_empty()
        || state["root_session_id"] != task
        || state["root_metadata"]["session_id"] != task
        || state["root_metadata"]["history_mode"] != "paginated"
        || !base.is_object()
        || state["history_dependencies"][0] != *base
        || !state["history_gap_ordinal"].is_null()
        || state["root_inline_replay_possible"] != false
        || !state["rebound_ordinal"].is_null()
    {
        return Ok(Opening::Invalid);
    }
    Ok(Opening::verified(
        &task,
        digest,
        base.clone(),
        usage.clone(),
    ))
}
