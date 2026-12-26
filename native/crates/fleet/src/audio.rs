//! Optional v1 extension. Keep all trusted candidates for the shared metrics
//! reader: ranking by call/receipt here would discard cross-generation evidence.
use crate::wire::{AudioEvent, digest, object, unique};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};

pub(crate) const KEY: &str = "audio_coverage_v1";
pub(crate) const TRUSTED: &str =
    "from ledger_audio_events join ledger_generations using(generation_id) where status='trusted'";

/// Retain the v2 snapshot signature. Coverage, optional-table state and
/// trusted events may change without a change to the language revision.
pub fn audio_stamp(db: &Connection) -> Result<String> {
    ensure!(!db.is_autocommit(), "expected a pinned audio snapshot");
    let projection = Audio::read(db)?;
    if let Some(ref audio) = projection {
        audio.check()?;
    }
    // Audio::read has already validated the optional schema, adoption
    // contract and every managed event binding, including untrusted rows.
    let present = db.table_exists(Some("main"), "ledger_audio_events")?;
    let (managed, combined): (bool, i64) = db.query_row(
        "select exists(select 1 from main.ledger_meta where key='native_v3_adopted'),
                exists(select 1 from main.ledger_meta where key='private_fleet_audio_v1' and value='1')",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let payload = serde_json::to_vec(&(projection, managed, present, combined))?;
    Ok(format!("audio-bound-v2:{:x}", Sha256::digest(payload)))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Audio {
    pub status: String,
    pub events: Vec<AudioEvent>,
}

// Absent is legacy. Explicit null and serde's positional struct form are not.
pub(crate) fn present<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Audio>, D::Error> {
    object(input).map(Some)
}

impl Audio {
    pub fn read(db: &Connection) -> Result<Option<Self>> {
        if !usage_ledger::audio::available(db)? {
            return Ok(None);
        }
        let raw: Option<String> = db
            .query_row("select value from ledger_meta where key=?", [KEY], |r| {
                r.get(0)
            })
            .optional()?;
        let Some(raw) = raw else { return Ok(None) };
        #[derive(Deserialize)]
        #[serde(transparent)]
        struct Marker(#[serde(deserialize_with = "unique")] BTreeMap<String, String>);
        let Marker(mut fields) = serde_json::from_str(&raw)?;
        let status = fields.remove("status").context("missing audio status")?;
        ensure!(fields.is_empty(), "invalid audio coverage");
        let events = AudioEvent::select(
            db,
            &format!(
                "select generation_id,call_hash,owner_hash,receipt_hash,timestamp_us,project_id,
                 kind,outcome,requested_ms,elapsed_ms,wav_bytes,allow_estimate {TRUSTED}
                 order by generation_id,call_hash"
            ),
        )?;
        Ok(Some(Self { status, events }))
    }

    pub fn check(&self) -> Result<()> {
        ensure!(
            matches!(self.status.as_str(), "complete" | "pending" | "partial"),
            "invalid audio coverage"
        );
        let mut seen = HashSet::new();
        for AudioEvent(
            gid,
            call,
            owner,
            receipt,
            at,
            project,
            kind,
            outcome,
            request,
            elapsed,
            wav,
            flag,
        ) in &self.events
        {
            ensure!(
                *gid > 0
                    && *project > 0
                    && digest(call)
                    && digest(owner)
                    && (receipt.is_empty() || digest(receipt))
                    && *at > 0
                    && matches!(kind.as_str(), "generate" | "extend" | "lookup")
                    && matches!(
                        outcome.as_str(),
                        "succeeded" | "attempted" | "failed" | "unverified"
                    )
                    && request.is_none_or(|ms| (100..=180_000).contains(&ms) && ms % 100 == 0)
                    && elapsed.is_none_or(|ms| ms >= 0)
                    && wav.is_none_or(|n| n > 0)
                    && (outcome != "succeeded" || (!receipt.is_empty() && wav.is_some()))
                    && matches!(flag, 0 | 1)
                    && seen.insert((*gid, call)),
                "invalid audio event"
            );
        }
        Ok(())
    }
}
