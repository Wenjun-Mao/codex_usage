//! Isolated restartable replay. Only allowlisted projections are persisted.
//! Failed or obsolete attempts cannot authorize an install for a new origin.
use crate::{
    checkpoint::{self, INVALID, STALE, Saved},
    history::History,
    invalidate,
    inventory::{Guards, sha},
    parser::{Mode, Parsed, Record, parse},
    plan::{Group, Work},
    schedule,
    state::State,
    store::Store,
    transitions::Candidate,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use usage_signals::ImageReplay;

pub(crate) mod returned;
pub const PROGRESS: &str = "stale append checkpoint: staged accounting replay pending";

pub fn verify_installs(db: &Connection, installed: &[(String, i64, i64)]) -> Result<()> {
    if installed.is_empty() {
        return Ok(());
    }
    let current = checkpoint::load(db)?;
    for (key, id, prior) in installed {
        let p = current.get(key).context(INVALID)?;
        ensure!(p.generation==Some(*id) && p.valid && p.guards.offset==p.size &&
            db.prepare_cached("select 1 from ledger_generations where generation_id=?1 and status='superseded'
                and exists (select 1 from ledger_meta where key='source-rebuild:'||?1)")?.exists([prior])?,INVALID);
        checkpoint::verify(db, key, p, true)?;
        let expected: String = db.prepare_cached(
            "select json_extract(value,'$.image_digest') from ledger_meta where key='source-rebuild:'||?"
        )?.query_row([prior], |r| r.get(0))?;
        let installed = ImageReplay::load(db, key, *id, p.guards.offset)?;
        ensure!(installed.fingerprint() == expected, INVALID);
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
pub struct Chunk {
    pub records: Vec<Record>,
    pub candidates: Vec<Candidate>,
    pub images: usage_signals::ImageBatch,
    #[serde(default)]
    pub audio: crate::audio::Batch,
    pub quota: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct ImageChunk {
    images: usage_signals::ImageBatch,
}

#[derive(Deserialize)]
struct SoundChunk {
    audio: crate::audio::Batch,
}

#[derive(Serialize, Deserialize)]
struct Cursor {
    origin: String,
    target: String,
    state: State,
    guards: Guards,
    pieces: usize,
    chain: String,
    has_images: bool,
}

pub struct Install {
    pub target: String,
    image_digest: String,
    has_images: bool,
    origin: String,
    pieces: usize,
    chain: String,
}

fn name(origin: &str) -> String {
    format!("native-replay-v1:{origin}")
}

impl Install {
    pub fn sounds<'a>(
        &'a self,
        db: &'a Connection,
    ) -> impl Iterator<Item = Result<crate::audio::Batch>> + 'a {
        self.read::<SoundChunk>(db).map(|chunk| Ok(chunk?.audio))
    }
    pub fn chunks<'a>(&'a self, db: &'a Connection) -> impl Iterator<Item = Result<Chunk>> + 'a {
        self.read(db)
    }

    fn read<'a, T: DeserializeOwned + 'a>(
        &'a self,
        db: &'a Connection,
    ) -> impl Iterator<Item = Result<T>> + 'a {
        let mut chain = self.origin.clone();
        (0..self.pieces).map(move |index| {
            let raw: String = db
                .prepare_cached("select value from schema_meta where key=?")?
                .query_row([format!("{}:{index}", name(&self.origin))], |r| r.get(0))?;
            chain = sha(format!("{chain}{}", sha(&raw)));
            if index + 1 == self.pieces {
                ensure!(chain == self.chain, INVALID)
            }
            Ok(serde_json::from_str(&raw)?)
        })
    }
    pub fn finish(&self, db: &Connection) -> Result<()> {
        let prefix = name(&self.origin);
        db.execute(
            "delete from schema_meta where key=?1 or key glob ?2",
            (&prefix, format!("{prefix}:*")),
        )?;
        Ok(())
    }
    pub fn retire(&self, store: &Store, key: &str, old: &Saved, parsed: &Parsed) -> Result<()> {
        let db = store.db;
        let generation = old.generation.context(INVALID)?;
        let receipt = json!({"version":1,"source_key":key,"replacement_key":self.target,
            "image_digest":self.image_digest,
            "origin_fingerprint":self.origin,"header_fingerprint":sha(serde_json::to_vec(parsed.state.root())?),
            "history_boundary_digest":parsed.state.history_boundary_digest,
            "captured_size":parsed.guards.offset,"head_sha256":parsed.guards.head,
            "boundary_sha256":parsed.guards.tail,"previous":{"generation_id":generation,
            "captured_size":old.guards.offset,"head_sha256":old.guards.head,"boundary_sha256":old.guards.tail,
            "record_count":old.count}});
        db.execute(
            "insert into ledger_meta values(?,?)",
            (format!("source-rebuild:{generation}"), receipt),
        )?;
        invalidate::complete(db, key, &self.target)?;
        // A semantic replacement may shift every response index. The
        // normalized evidence remains attached to its immutable generation;
        // never let the replacement inherit parser-side timing by index.
        for table in [
            "speed_cache_facts",
            "speed_cache_tools",
            "speed_cache_dirty",
            "speed_cache_uncertain_tools",
        ] {
            db.execute(&format!("delete from {table} where file_key=?"), [key])?;
        }
        if key != self.target {
            ensure!(db.execute("update ledger_generations set status='superseded',completed_at=? where generation_id=? and status='trusted'",(&store.now,generation))?==1,INVALID);
            db.execute("update ledger_sources set is_missing=1,is_stale=0,error='',stale_reason='',missing_since=? where source_key=?",(&store.now,key))?;
            db.execute("insert or ignore into dirty_transition_tasks select distinct thread_id from transition_candidates where file_key=?",[key])?;
            for table in [
                "files",
                "parser_checkpoints",
                "session_metadata",
                "usage_records",
                "transition_candidates",
            ] {
                db.execute(&format!("delete from {table} where file_key=?"), [key])?;
            }
            db.execute(
                "update quota_cache set file_key=? where file_key=?",
                (&self.target, key),
            )?;
        }
        Ok(())
    }
}

fn save(db: &Connection, install: Install, parsed: Parsed) -> Result<()> {
    // QuotaCache owns its canonical codec. Never expose a partial stage to
    // the separate quota recovery lane.
    let scratch = Connection::open_in_memory()?;
    scratch.execute_batch(
        "create table quota_cache(file_key,observation_key primary key,observation_json)",
    )?;
    parsed.quota.stage(&scratch, "stage")?;
    let quota = scratch
        .prepare("select observation_key,observation_json from quota_cache")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let has_images = install.has_images || !parsed.images.is_empty();
    let raw = serde_json::to_string(&Chunk {
        images: parsed.images,
        audio: parsed.audio,
        records: parsed.records,
        candidates: parsed.candidates,
        quota,
    })?;
    let prefix = name(&install.origin);
    let chain = sha(format!("{}{}", install.chain, sha(&raw)));
    db.execute(
        "insert into schema_meta values(?,?)",
        (format!("{prefix}:{}", install.pieces), raw),
    )?;
    let data = serde_json::to_string(&Cursor {
        has_images,
        state: parsed.state,
        guards: parsed.guards,
        target: install.target,
        origin: install.origin,
        pieces: install.pieces + 1,
        chain,
    })?;
    db.execute(
        "insert or replace into schema_meta values(?,?)",
        (prefix, serde_json::to_string(&(sha(&data), data))?),
    )?;
    Ok(())
}

pub fn slice(
    db: &Connection,
    key: &str,
    g: &Group,
    old: &Saved,
    h: &mut History<'_>,
) -> Result<Option<Work>> {
    prepare(db, key, g, old, h, None)
}

/// A private, fully replayed archive must pass the ordinary retirement,
/// ownership, normalized event, and image checks before publication.
pub(crate) fn prepare(
    db: &Connection,
    key: &str,
    g: &Group,
    old: &Saved,
    h: &mut History<'_>,
    replay: Option<Parsed>,
) -> Result<Option<Work>> {
    let source = &h.inventory.files[g.files[0]];
    let epoch = invalidate::epoch(db, key)?;
    if g.pruned {
        ensure!(replay.is_none(), INVALID);
        checkpoint::verify_pruned(db, key, old).context(returned::CONFLICT)?;
    } else {
        checkpoint::verify(db, key, old, true)?;
    }
    ensure!(
        old.device != 0 && old.inode != 0 && source.stamp.inode != 0,
        INVALID
    );
    let images = ImageReplay::load(db, key, old.generation.context(INVALID)?, old.guards.offset)?;
    let origin = sha(serde_json::to_vec(&(
        // Chunks from older writers lack standalone completion evidence.
        (
            if g.pruned {
                "returned-transition-prefix-v3"
            } else if replay.is_some() {
                "archive-v4-receipts"
            } else {
                "image-batch-v6-receipts"
            },
            images.fingerprint(),
        ),
        key,
        &old.path,
        old.device,
        old.inode,
        &old.guards,
        old.count,
        old.candidates,
        old.generation,
        &old.digest,
        old.parsed_at.as_str(),
        epoch,
        &g.members,
        source.name(),
    ))?);
    let previous: Option<String> = db
        .query_row(
            "select value from schema_meta where key=?",
            [name(&origin)],
            |r| r.get(0),
        )
        .optional()?;
    let mut install = Install {
        target: String::new(),
        image_digest: String::new(),
        has_images: false,
        pieces: 0,
        chain: origin.clone(),
        origin,
    };
    let mut start = 0;
    let mut state = State::initial(source);
    if let Some(raw) = previous {
        ensure!(replay.is_none(), INVALID);
        let (digest, data): (String, String) = serde_json::from_str(&raw)?;
        ensure!(sha(&data) == digest, INVALID);
        let c: Cursor = serde_json::from_str(&data)?;
        start = c.guards.offset;
        ensure!(
            c.origin == install.origin
                && c.pieces > 0
                && start > 0
                && c.state.valid(&c.target, source.id.as_ref())
                && source.windows(start, &mut h.bytes)?.guards(start) == c.guards,
            INVALID
        );
        let mut proof = State::initial(source);
        proof.metadata = c.state.root().clone();
        h.seed(&mut proof, source, false)?;
        ensure!(
            proof.history_boundary_digest == c.state.history_boundary_digest
                && proof.history_dependencies == c.state.history_dependencies,
            STALE
        );
        install.target = c.target;
        install.has_images = c.has_images;
        install.pieces = c.pieces;
        install.chain = c.chain;
        state = c.state;
    }
    let rebound = old
        .state
        .as_ref()
        .is_some_and(|s| s.rebound_ordinal.is_some());
    let mut parsed = if let Some(parsed) = replay {
        ensure!(
            !rebound && !parsed.more && parsed.guards.offset == source.stamp.size,
            INVALID
        );
        parsed
    } else {
        if g.pruned && start < old.guards.offset {
            h.quantum = h.quantum.min(old.guards.offset - start);
        }
        parse(source, h, state, start, Mode::Replay { rebound })?
    };
    ensure!(!parsed.conflict, crate::counters::CONFLICT);
    ensure!(parsed.guards.offset > start, STALE);
    let root = parsed.state.root_metadata.as_ref().context(INVALID)?;
    let target = root.identity(source.id.as_ref())?.0;
    ensure!(
        root.session_id == old.session
            && parsed.state.valid(&target, source.id.as_ref())
            && parsed.state.history_gap_ordinal.is_none()
            && (!rebound || parsed.state.rebound_ordinal.is_some()),
        INVALID
    );
    if !old.legacy {
        let prior = old.state.as_ref().context(INVALID)?;
        ensure!(
            target == key && (prior.root().history_mode != "paginated" || prior.root() == root),
            STALE
        );
    } else {
        if source
            .id
            .as_ref()
            .is_some_and(|id| id.logical != id.physical)
        {
            ensure!(root.history_mode == "paginated", INVALID);
        }
        if let Some(prior) = &old.state
            && prior.root().history_mode == "paginated"
        {
            ensure!(prior.root() == root, INVALID);
        }
    }
    if g.pruned {
        ensure!(target == key && root.history_base.is_none(), INVALID);
        if parsed.guards.offset == old.guards.offset {
            returned::verify_prefix(db, key, old, &install, &parsed).context(returned::CONFLICT)?;
        }
    }
    if target != key {
        ensure!(root.history_mode=="paginated" && !db.prepare("select 1 from files where file_key=?1
            union all select 1 from ledger_sources where source_key=?1
            union all select 1 from parser_checkpoints where file_key=?1
            union all select 1 from usage_records where file_key=?1
            union all select 1 from quota_cache where file_key=?1
            union all select 1 from transition_candidates where file_key=?1
            union all select 1 from image_operations where file_key=?1
            union all select 1 from session_metadata where file_key=?1
            union all select 1 from speed_cache_facts where file_key=?1
            union all select 1 from speed_cache_tools where file_key=?1
            union all select 1 from speed_cache_uncertain_tools where file_key=?1
            union all select 1 from schema_meta where key in ('history-invalidation:'||?1,'history-invalidation-pending:'||?1)")?
            .exists([&target])?,INVALID);
    }
    ensure!(start == 0 || install.target == target, INVALID);
    install.target = target;
    if parsed.guards.offset < source.stamp.size {
        ensure!(parsed.more, STALE);
        save(db, install, parsed)?;
        return Ok(None);
    }
    ensure!(
        parsed.guards.offset >= old.guards.offset && parsed.state.row_drain == json!({}),
        STALE
    );
    if old
        .state
        .as_ref()
        .is_some_and(|s| s.history_gap_ordinal.is_some())
    {
        let records = install
            .chunks(db)
            .flat_map(|chunk| match chunk {
                Ok(c) => c.records.into_iter().map(Ok).collect::<Vec<_>>(),
                Err(e) => vec![Err(e)],
            })
            .chain(parsed.records.iter().cloned().map(Ok));
        checkpoint::verify_restoration(db, key, records)?;
    }
    // Language-only chunks need no extra pass. Store still verifies the
    // complete chain on installation, including when this pass is skipped.
    let count = if install.has_images {
        install.pieces
    } else {
        0
    };
    let (digest, settled) = images.verify(
        db,
        &install.target,
        install
            .read::<ImageChunk>(db)
            .take(count)
            .map(|chunk| Ok(chunk?.images)),
        &mut parsed.images,
        &parsed.state.image_capture,
    )?;
    if images.has_pending() {
        // An allowlisted invocation excludes the prompt. Do not join a
        // result to a lookalike invocation from a rewritten prefix.
        let n = old.guards.offset;
        let cost = schedule::guard_bytes(n);
        ensure!(h.extra + cost <= schedule::EXTRA, schedule::DEFER);
        h.extra += cost;
        ensure!(
            (!settled || parsed.guards.offset > n)
                && source.windows(n, &mut h.bytes)?.guards(n) == old.guards,
            "stale append checkpoint: conflicting image accounting"
        );
    }
    install.image_digest = digest;
    Ok(Some(Work {
        parsed,
        stage: Some(install),
        append: false,
        replace: true,
    }))
}
