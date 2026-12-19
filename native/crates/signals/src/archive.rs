//! Timing companion to ingest's verified continuation replay. Ingest owns
//! source admission, parser byte order, the final file pins and transaction.
mod buffer;
use crate::{
    inventory,
    opening::{self, Opening},
    rows,
    session::{Context, Output, Session},
    settle,
    source::{Cursor, SLICE, Source, WINDOW},
};
use anyhow::{Context as _, Result, ensure};
use buffer::Buffer;
use rusqlite::{Connection, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Component, Path};

const INVALID: &str = "unverified archive timing";

/// Single-use projection. It retains no rollout bodies and opens no files.
pub struct ArchiveTiming {
    context: Context,
    session: Session,
    index: i64,
    position: u64,
    size: u64,
    head: Sha256,
    boundary: Sha256,
    evidence: Buffer,
    failed: bool,
    terminated: bool,
}

impl ArchiveTiming {
    /// Supply the verified ancestor's boundary, counter and logical task,
    /// and the leaf's exact decompressed extent, before replay starts.
    pub fn new(
        home: &Path,
        stem: &str,
        digest: &str,
        base: Value,
        usage: Value,
        task: &str,
        size: u64,
    ) -> Result<Self> {
        let opening = Opening::verified(task, digest, base, usage);
        ensure!(
            matches!(opening, Opening::Verified(_)) && size > 0 && !stem.is_empty(),
            INVALID
        );
        Ok(Self {
            context: Context {
                home: std::path::absolute(home)?,
                stem: stem.into(),
                images: false,
                opening,
                first: None,
            },
            session: Session::initial(stem),
            index: 0,
            position: 0,
            size,
            head: Sha256::new(),
            boundary: Sha256::new(),
            evidence: Buffer::default(),
            failed: false,
            terminated: false,
        })
    }

    /// Feed each admitted row, or each fragment of a drained row, exactly
    /// once. Include delimiters and skipped bytes, never pending read-ahead.
    pub fn observe(&mut self, raw: &[u8]) -> Result<()> {
        ensure!(!self.failed, INVALID);
        self.failed = true;
        let len = raw.len() as u64;
        ensure!(
            len > 0 && len <= SLICE && len <= self.size - self.position,
            INVALID
        );
        let mut output = Output::default();
        let end = self.position + len;
        let used = rows::parse(
            raw,
            end == self.size,
            &mut self.session,
            &self.context,
            &mut self.index,
            &mut output,
        )?;
        ensure!(
            used == raw.len() && output.headers == usize::from(self.position == 0),
            INVALID
        );
        if self.position == 0 {
            self.context.opening.check(&self.session)?;
        }
        self.evidence.push(output.speed)?;
        let prefix = WINDOW.saturating_sub(self.position).min(len);
        let suffix = self
            .size
            .saturating_sub(WINDOW)
            .saturating_sub(self.position)
            .min(len);
        self.head.update(&raw[..prefix as usize]);
        self.boundary.update(&raw[suffix as usize..]);
        self.position = end;
        self.terminated = raw.ends_with(b"\n");
        self.failed = false;
        Ok(())
    }

    /// Grow the pinned extent only after ingest has verified the old
    /// windows at the admitted byte offset. Borrow, never retain, that tail.
    pub fn extend_size(&mut self, new_size: u64, old_tail: &[u8]) -> Result<()> {
        ensure!(!self.failed, INVALID);
        self.failed = true;
        ensure!(
            new_size > self.size
                && self.position == self.size
                && self.terminated
                && old_tail.len() as u64 == WINDOW.min(self.size),
            INVALID
        );
        ensure!(
            Sha256::digest(old_tail) == self.boundary.clone().finalize(),
            INVALID
        );
        let overlap = self.size.saturating_sub(new_size.saturating_sub(WINDOW)) as usize;
        self.boundary = Sha256::new_with_prefix(&old_tail[old_tail.len() - overlap..]);
        self.size = new_size;
        self.failed = false;
        Ok(())
    }

    fn checked(&self, db: &Connection, key: &str, id: i64) -> Result<Source> {
        ensure!(
            !db.is_autocommit() && !self.failed && self.terminated && self.position == self.size,
            INVALID
        );
        let s = inventory::source(db, id)?.context(INVALID)?;
        let mut relative = s.path.strip_prefix(&self.context.home)?.components();
        ensure!(
            matches!(relative.next(),Some(Component::Normal(n)) if n=="sessions"||n=="archived_sessions")
                && relative.all(|p| matches!(p, Component::Normal(_)))
                && s.path.file_stem().and_then(|v| v.to_str()) == Some(&self.context.stem)
                && s.key == key
                && s.inode != 0
                && s.size == self.size
                && s.records == self.index
                && s.head == hex::encode(self.head.clone().finalize())
                && s.boundary == hex::encode(self.boundary.clone().finalize())
                && opening::load(db, &s)? == self.context.opening
                && inventory::meta(db, "speed_metric_version")?.as_deref() == Some("1")
                && inventory::meta(db, &inventory::cursor_key(id))?.is_none(),
            INVALID
        );
        self.context.opening.check(&self.session)?;
        let language: Value = db
            .prepare_cached("SELECT state_json FROM parser_checkpoints WHERE file_key=?")?
            .query_row([key], |r| r.get(0))?;
        let signal = serde_json::to_value(&self.session)?;
        ensure!(
            language["history_baseline_pending"] == false
                && language["row_drain"] == serde_json::json!({})
                && signal["row_drain"] == language["row_drain"]
                && [
                    "root_session_id",
                    "root_session_is_fork",
                    "root_inline_replay_possible",
                    "current_model",
                    "current_turn_id",
                    "current_effort",
                    "previous_usage"
                ]
                .iter()
                .all(|k| signal[k] == language[k]),
            INVALID
        );
        let metadata = &self.session.metadata;
        let role = if metadata.is_subagent {
            "subagent"
        } else {
            "root"
        };
        ensure!(
            db.prepare_cached(
                "SELECT (SELECT count(*) FROM ledger_usage_events WHERE generation_id=?1)=?2
             AND NOT EXISTS(SELECT 1 FROM speed_recovery WHERE generation_id=?1)
             AND NOT EXISTS(SELECT 1 FROM ledger_speed_facts WHERE generation_id=?1)
             AND NOT EXISTS(SELECT 1 FROM ledger_speed_identities WHERE generation_id=?1)
             AND NOT EXISTS(SELECT 1 FROM ledger_usage_events WHERE generation_id=?1
               AND (parent_task_id!=?3 OR usage_role!=?4))"
            )?
            .query_row((id, s.records, &metadata.parent_thread_id, role), |r| r
                .get::<_, bool>(0))?,
            INVALID
        );
        self.evidence.check(db, &s)?;
        Ok(s)
    }

    /// After materializing the new generation in the ingest transaction.
    /// Propagate errors to roll back the entire generation swap.
    pub fn publish(self, db: &Connection, key: &str, generation: i64) -> Result<()> {
        let s = self.checked(db, key, generation)?;
        let cursor = Cursor {
            byte_offset: s.size,
            next_record_index: s.records,
            next_candidate_index: 0,
            source_device: s.device,
            source_inode: s.inode,
            head_sha256: s.head.clone(),
            boundary_sha256: s.boundary.clone(),
            session_id: self.session.task().into(),
            state_json: serde_json::to_string(&self.session)?,
            replay: None,
        };
        inventory::reconcile(db)?;
        inventory::clear_old_cache(db, &s)?;
        self.evidence.cache(db, key)?;
        let mut ids = settle::Ids::new();
        settle::publish(db, key, generation, &mut ids)?;
        settle::resolve(db, ids)?;
        let (status, reason) = settle::status(db, generation)?;
        db.execute(
            "INSERT INTO speed_recovery(generation_id,target_offset,status,reason,latest_us)
            SELECT ?1,?2,?3,?4,coalesce(max(timestamp_us),0)
            FROM ledger_usage_events WHERE generation_id=?1",
            params![generation, i64::try_from(s.size)?, status, reason],
        )?;
        inventory::put(
            db,
            &inventory::cursor_key(generation),
            &serde_json::to_string(&cursor)?,
        )?;
        settle::touch(db)
    }
}
