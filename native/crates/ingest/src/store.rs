use crate::{
    checkpoint::{RECEIPT, Receipt, Saved},
    counters::{CONFLICT, GAP},
    events::{Job, aliases},
    inventory::{Source, sha},
    plan::{Group, Work},
    project::Project,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::json;

pub struct Store<'a> {
    pub db: &'a Connection,
    pub now: String,
}

impl Store<'_> {
    pub fn missing(&self, key: &str) -> Result<()> {
        self.db.execute(
            "update files set missing_since=?, is_missing=1 where file_key=?",
            (&self.now, key),
        )?;
        self.db.execute(
            "update session_metadata set is_missing=1 where file_key=?",
            [key],
        )?;
        self.db.execute(
            "update ledger_sources set missing_since=?, is_missing=1 where source_key=?",
            (&self.now, key),
        )?;
        Ok(())
    }
    pub fn error(
        &self,
        key: &str,
        source: &Source,
        prior: Option<&Saved>,
        error: &str,
    ) -> Result<bool> {
        if let Some(p) = prior
            && (p.generation.is_some() || p.protected)
        {
            // A bad or partial header must not erase the original inventory
            // proof. Only a successful same-thread parse can replace it.
            if p.retry_thread {
                return Ok(false);
            }
            if p.error == error
                && !p.missing
                && p.size == source.stamp.size
                && p.mtime == source.stamp.mtime
            {
                return Ok(false);
            }
            // Do not move the retained path, inode or parse extent on failed proof.
            self.db.execute(
                "update files set error=?, size_bytes=?, mtime_ns=?, is_missing=0, missing_since=null where
                 file_key=?",
                params![error, i64::try_from(source.stamp.size)?, source.stamp.mtime, key],
            )?;
            self.db.execute(
                "update ledger_sources set is_stale=1, error=?1, stale_reason=?1,
                 size_bytes=?2, mtime_ns=?3, is_missing=0, missing_since=null where source_key=?4",
                params![
                    error,
                    i64::try_from(source.stamp.size)?,
                    source.stamp.mtime,
                    key
                ],
            )?;
        } else {
            if let Some(p) = prior
                && p.error == error
                && !p.missing
                && p.path == source.name()
                && p.size == source.stamp.size
                && p.mtime == source.stamp.mtime
            {
                return Ok(false);
            }
            self.source(key, source, None, error)?;
        }
        Ok(true)
    }
    fn source(&self, key: &str, s: &Source, task: Option<&str>, err: &str) -> Result<i64> {
        let dir = s.dir.to_str().unwrap();
        let stamp = s.stamp;
        self.db.prepare_cached(
            "insert into files(file_key, path, session_dir, storage_state, size_bytes, mtime_ns, parsed_at,
             last_seen_at, missing_since, is_missing, session_id, error)
             values(?,?,?,?,?,?,?,?,'',0,?,?) on conflict(file_key) do update set
             path=excluded.path, session_dir=excluded.session_dir, storage_state=excluded.storage_state,
             size_bytes=excluded.size_bytes, mtime_ns=excluded.mtime_ns, parsed_at=excluded.parsed_at,
             last_seen_at=excluded.last_seen_at, missing_since='', is_missing=0, session_id=excluded.session_id,
             error=excluded.error",
        )?
        .execute(params![
            key,
            s.name(),
            dir,
            s.storage,
            i64::try_from(stamp.size)?,
            stamp.mtime,
            if task.is_some() { self.now.as_str() } else { "" },
            self.now,
            task,
            if err == GAP { "" } else { err }
        ])?;
        Ok(self.db.prepare_cached(
            "insert into ledger_sources(source_key, path, session_dir, storage_state, source_device,
             source_inode,
             size_bytes, mtime_ns, last_seen_at, missing_since, is_missing, is_stale, stale_reason, error)
             values(?1,?2,?3,?4,?5,?6,?7,?8,?9, null,0,?10,?11,?11)
             on conflict(source_key) do update set path=excluded.path, session_dir=excluded.session_dir,
             storage_state=excluded.storage_state,
             source_device=excluded.source_device, source_inode=excluded.source_inode,
             size_bytes=excluded.size_bytes, mtime_ns=excluded.mtime_ns,
             last_seen_at=excluded.last_seen_at, missing_since=null, is_missing=0, is_stale=excluded.is_stale,
             stale_reason=excluded.stale_reason, error=excluded.error
             returning source_id",
        )?
        .query_row(params![
            key,
            s.name(),
            dir,
            s.storage,
            stamp.device.to_string(),
            stamp.inode.to_string(),
            i64::try_from(stamp.size)?,
            stamp.mtime,
            self.now,
            !err.is_empty(),
            err
        ], |r| r.get(0))?)
    }

    pub(super) fn observe_growth(
        &self,
        key: &str,
        original: &Source,
        s: &Source,
        saved: Saved,
    ) -> Result<()> {
        let mut proof = saved.receipt.context("missing growth receipt")?;
        ensure!(
            !proof.more
                && proof.generation == saved.generation
                && proof.offset == saved.guards.offset
                && proof.offset < s.stamp.size
                && proof.members == [(original.name().to_owned(), original.stamp)],
            "unexpected growth receipt"
        );
        proof.more = true;
        proof.members[0].1 = s.stamp;
        self.source(key, s, Some(&saved.session), "")?;
        let size = i64::try_from(s.stamp.size)?;
        let estimate = size
            .checked_add(4096)
            .context("growing session too large")?;
        ensure!(self.db.execute(
            "update session_metadata set session_bytes=?, estimated_sync_bytes=? where file_key=?",
            params![size, estimate, key],
        )? == 1, "missing growing session");
        ensure!(
            self.db.execute(
                "update schema_meta set value=? where key=?",
                (serde_json::to_string(&proof)?, format!("{RECEIPT}{key}")),
            )? == 1,
            "missing growth receipt"
        );
        Ok(())
    }

    pub fn publish(
        &self,
        key: &str,
        s: &Source,
        group: &Group,
        old: Option<&Saved>,
        work: Work,
    ) -> Result<Job> {
        let db = self.db;
        // Prove the prior occurrence before updating either of the shared
        // checkpoint and trusted generation rows.
        let prefix = if work.append {
            let p = old.context("missing image prefix")?;
            Some(usage_signals::verified_prefix(
                db,
                key,
                p.generation.context("missing image generation")?,
                p.guards.offset,
            )?)
        } else {
            None
        };
        let mut images = usage_signals::ImageBatch::default();
        let mut staged_audio = false;
        let parsed = work.parsed;
        let state = &parsed.state;
        let root = state.root();
        let guard = &parsed.guards;
        let (mut start, mut first_candidate) = if let Some(p) = old
            && work.append
        {
            if p.path != s.name() {
                db.execute(
                    "update usage_records set file_path=? where file_key=?",
                    (s.name(), key),
                )?;
            }
            (p.count, p.candidates)
        } else {
            if old.is_some_and(|p| p.generation.is_some()) {
                db.execute(
                    "insert or ignore into dirty_transition_tasks select distinct thread_id from transition_candidates
                     where file_key=?",[key])?;
                db.execute("delete from usage_records where file_key=?", [key])?;
                db.execute("delete from transition_candidates where file_key=?", [key])?;
            }
            (0, 0)
        };
        let mut staged_last = None;
        if let Some(stage) = &work.stage {
            for chunk in stage.chunks(db) {
                let mut chunk = chunk?;
                self.facts(
                    key,
                    s,
                    root,
                    &chunk.records,
                    &chunk.candidates,
                    start,
                    first_candidate,
                )?;
                start += chunk.records.len() as i64;
                first_candidate += chunk.candidates.len() as i64;
                if let Some(r) = chunk.records.pop() {
                    staged_last = Some(r);
                }
                images.extend(chunk.images);
                staged_audio |= !chunk.audio.is_empty();
                for (id, json) in chunk.quota {
                    db.prepare_cached("insert or ignore into quota_cache values(?,?,?)")?
                        .execute((key, id, json))?;
                }
            }
            if !staged_audio {
                stage.finish(db)?;
            }
        }
        let count = start + parsed.records.len() as i64;
        let next = first_candidate + parsed.candidates.len() as i64;
        let source = self.source(
            key,
            s,
            Some(&root.session_id),
            if parsed.conflict {
                CONFLICT
            } else if state.history_gap_ordinal.is_some() {
                GAP
            } else {
                ""
            },
        )?;
        self.facts(
            key,
            s,
            root,
            &parsed.records,
            &parsed.candidates,
            start,
            first_candidate,
        )?;
        if work.append && parsed.records.is_empty() {
            db.prepare_cached(
                "update session_metadata set file_path=?, session_dir=?, storage_state=?, is_missing=0,
                 session_bytes=?, estimated_sync_bytes=? where file_key=?",
            )?
            .execute(params![
                s.name(),
                s.dir.to_str(),
                s.storage,
                i64::try_from(s.stamp.size)?,
                i64::try_from(s.stamp.size)? + 4096,
                key
            ])?;
        } else {
            let last = parsed.records.last().or(staged_last.as_ref());
            let project = last
                .map(|r| r.project.clone())
                .unwrap_or_else(|| Project::from_metadata(root, Some(&s.project_root)));
            db.prepare_cached(
                "insert or replace into session_metadata(file_key, file_path, session_dir, storage_state,
                 is_missing,
                 session_id, cwd, project_key, project_label, project_aliases_json, git_repository_url, git_branch,
                 memory_mode, has_base_instructions, session_bytes, estimated_sync_bytes)
                 values(?,?,?,?,0,?,?,?,?,?,?,?,?,?,?,?)",
            )?
            .execute(params![
                key,
                s.name(),
                s.dir.to_str(),
                s.storage,
                last.map_or(&root.session_id, |r| &r.task),
                project.cwd,
                project.key,
                project.label,
                aliases(&project.aliases),
                project.repository,
                project.branch,
                root.memory_mode,
                root.has_base_instructions,
                i64::try_from(s.stamp.size)?,
                i64::try_from(s.stamp.size)? + 4096
            ])?;
        }

        let mut serialized = serde_json::to_value(state)?;
        serialized.sort_all_objects();
        let raw = serde_json::to_string(&serialized)?;
        parsed.quota.stage(db, key)?;
        db.prepare_cached(
            "insert or replace into parser_checkpoints(file_key, byte_offset, next_record_index,
             next_candidate_index,
             source_device, source_inode, head_sha256, boundary_sha256, session_id, state_json)
             values(?,?,?,?,?,?,?,?,?,?)",
        )?
        .execute(params![
            key,
            i64::try_from(guard.offset)?,
            count,
            next,
            s.stamp.device.to_string(),
            s.stamp.inode.to_string(),
            guard.head,
            guard.tail,
            root.session_id,
            raw
        ])?;
        if root.history_mode == "paginated" {
            crate::handoff::publish_replicas(db, key, s.name(), &group.members)?;
            let physical = &s.id.as_ref().unwrap().physical;
            db.prepare_cached("insert or ignore into schema_meta(key,value) values(?,?)")?
            .execute((
                format!("paginated-physical:{physical}"),
                json!({"version":1,"physical_id":physical,"logical_id":root.session_id,"canonical_key":key}),
            ))?;
        }
        let generation = if work.replace {
            db.prepare_cached(
                "update ledger_generations set status='superseded', completed_at=? where source_id=? and
                 status='trusted'",
            )?
            .execute((&self.now, source))?;
            db.prepare_cached(
                "insert into ledger_generations(source_id, generation_key, generation_number, status, captured_size,
                 captured_mtime_ns, head_sha256, boundary_sha256, record_count, captured_at, completed_at)
                 select ?1,'occurrence:'||n, n,'trusted',?2,?3,?4,?5,?6,?7,?7 from
                 (select coalesce(max(generation_number),0)+1 n from ledger_generations where source_id=?1)
                 returning generation_id",
            )?
            .query_row(params![
                source,
                i64::try_from(guard.offset)?,
                s.stamp.mtime,
                guard.head,
                guard.tail,
                count,
                self.now
            ], |r| r.get(0))?
        } else {
            let id = old.and_then(|p| p.generation).unwrap();
            let changed = db.prepare_cached(
                "update ledger_generations set captured_size=?, captured_mtime_ns=?, head_sha256=?,
                 boundary_sha256=?,
                 record_count=?, completed_at=? where generation_id=? and status='trusted'",
            )?
            .execute(params![
                i64::try_from(guard.offset)?,
                s.stamp.mtime,
                guard.head,
                guard.tail,
                count,
                self.now,
                id
            ])?;
            ensure!(changed == 1, "lost trusted generation");
            id
        };
        images.extend(parsed.images);
        images.publish(db, key, generation, prefix)?;
        let rotated = old
            .and_then(|p| p.generation)
            .filter(|_| work.append && work.replace);
        let proof = Receipt {
            generation: Some(generation),
            more: parsed.more,
            members: group.members.clone(),
            offset: guard.offset,
            state_digest: sha(raw),
        };
        db.prepare_cached("insert or replace into schema_meta(key,value) values(?,?)")?
            .execute((format!("{RECEIPT}{key}"), serde_json::to_string(&proof)?))?;
        Ok(Job {
            audio: crate::audio::Publication {
                current: parsed.audio,
                prefix: rotated,
                staged: work.stage.filter(|_| staged_audio),
            },
            key: key.to_string(),
            generation,
            start: if work.replace { 0 } else { start },
            count,
            title: root.session_id.clone(),
        })
    }
}
