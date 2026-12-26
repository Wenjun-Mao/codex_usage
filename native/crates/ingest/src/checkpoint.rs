use crate::{
    handoff::FailedInventory,
    inventory::{Guards, Physical, Stamp, sha},
    state::State,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, path::Path};

pub const STALE: &str =
    "stale append checkpoint: source no longer satisfies the guarded append-only contract";
pub const INVALID: &str = "stale append checkpoint: inconsistent stored generation";
pub const DEPENDENCY: &str = "stale append checkpoint: history_dependency_changed";
pub const RECEIPT: &str = "native-language-v1:";

#[derive(Serialize, Deserialize)]
pub struct Receipt {
    #[serde(default)]
    pub generation: Option<i64>,
    #[serde(default)]
    pub more: bool,
    pub members: Vec<(String, Stamp)>,
    pub offset: u64,
    pub state_digest: String,
}

pub struct Saved {
    pub session: String,
    pub bound: bool,
    pub legacy: bool,
    pub digest: String,
    pub parsed_at: String,
    pub path: String,
    pub size: u64,
    pub mtime: i64,
    pub missing: bool,
    pub error: String,
    pub guards: Guards,
    pub inode: u64,
    pub device: u64,
    pub count: i64,
    pub candidates: i64,
    pub generation: Option<i64>,
    pub state: Option<State>,
    pub valid: bool,
    pub pending: bool,
    pub protected: bool,
    pub retry_thread: bool,
    pub receipt: Option<Receipt>,
}
pub type Catalog = HashMap<String, Saved>;

pub fn load(db: &Connection) -> Result<Catalog> {
    load_entries(db, None)
}

/// Idle work must not deserialize every unrelated historical checkpoint or
/// repair a foreign receipt. Only the foreground inventory may do the latter.
pub(crate) fn selected(db: &Connection, key: &str) -> Result<Option<Saved>> {
    Ok(load_entries(db, Some(key))?.remove(key))
}

fn load_entries(db: &Connection, selected: Option<&str>) -> Result<Catalog> {
    let mut sql = String::from(
        "select f.file_key, f.path, f.size_bytes, f.mtime_ns, f.is_missing, coalesce(f.error,''),
         coalesce(p.session_id,''), coalesce(p.byte_offset,0), coalesce(p.head_sha256,''),
         coalesce(p.boundary_sha256,''),
         p.source_device, p.source_inode, coalesce(p.next_record_index,0),
         coalesce(p.next_candidate_index,0),
         p.state_json, g.generation_id,
         coalesce(g.captured_size=p.byte_offset and g.head_sha256=p.head_sha256 and
         g.boundary_sha256=p.boundary_sha256
         and g.record_count=p.next_record_index and s.source_inode=p.source_inode and
         s.source_device=p.source_device
         and p.session_id=f.session_id and s.path=f.path and f.parsed_at!='',0),
         pending.key is not null, proof.value, f.parsed_at!='', p.file_key is not null, f.parsed_at,
         legacy.value
         from files f left join parser_checkpoints p using(file_key)
         left join ledger_sources s on s.source_key=f.file_key
         left join ledger_generations g on g.source_id=s.source_id and g.status='trusted'
         left join schema_meta pending on pending.key='history-invalidation-pending:'||f.file_key
         left join schema_meta legacy on legacy.key='native-upgrade:'||f.file_key
         left join schema_meta proof on proof.key=?||f.file_key",
    );
    if selected.is_some() {
        sql.push_str(" where f.file_key=?2");
    }
    let mut q = db.prepare_cached(&sql)?;
    let mut rows = match selected {
        Some(key) => q.query([RECEIPT, key])?,
        None => q.query([RECEIPT])?,
    };
    let mut all = HashMap::new();
    while let Some(r) = rows.next()? {
        let key: String = r.get(0)?;
        let path: String = r.get(1)?;
        let task: String = r.get(6)?;
        let raw = r.get::<_, Option<String>>(14)?.unwrap_or_default();
        let state = serde_json::from_str::<State>(&raw).ok();
        let offset = u64::try_from(r.get::<_, i64>(7)?)?;
        let proof = r.get::<_, Option<String>>(18)?;
        let receipt = proof
            .as_deref()
            .and_then(|s| serde_json::from_str::<Receipt>(s).ok());
        let generation = r.get::<_, Option<i64>>(15)?;
        let marker = r.get::<_, Option<String>>(22)?;
        let error: String = r.get(5)?;
        let digest = sha(&raw);
        let legacy = proof.is_none()
            && !raw.is_empty()
            && serde_json::from_str::<Value>(&raw).is_ok_and(|v| {
                v["root_metadata"].is_object()
                    && v["root_session_id"] == task
                    && (v.get("history_dependencies").is_none()
                        || v["root_metadata"].get("history_mode").is_none()
                        || v.get("history_boundary_digest").is_none()
                        || error.contains("accounting_upgrade")
                        || marker.as_ref() == Some(&digest))
            });
        let valid = r.get::<_, bool>(16)?
            && (proof.is_none() || receipt.is_some())
            && r.get::<_, i64>(12)? >= 0
            && r.get::<_, i64>(13)? >= 0
            && state.as_ref().is_some_and(|s| {
                s.root().session_id == task
                    && valid_owner(s, &key, Physical::parse(Path::new(&path)).as_ref())
            });
        let parsed = r.get::<_, bool>(19)?;
        let checkpoint = r.get::<_, bool>(20)?;
        let pending = r.get::<_, bool>(17)?;
        let inventory = if generation.is_none()
            && parsed
            && !checkpoint
            && !pending
            && proof.is_none()
            && marker.is_none()
        {
            crate::handoff::failed_inventory(db, &key, &path, &error)?
        } else {
            None
        };
        let protected = generation.is_none()
            && (parsed || checkpoint)
            && !matches!(inventory, Some(FailedInventory::Placeholder));
        all.insert(
            key,
            Saved {
                session: task,
                bound: r.get(16)?,
                legacy,
                digest,
                parsed_at: r.get(21)?,
                path,
                size: u64::try_from(r.get::<_, i64>(2)?)?,
                mtime: r.get(3)?,
                missing: r.get(4)?,
                error,
                guards: Guards {
                    offset,
                    head: r.get(8)?,
                    tail: r.get(9)?,
                },
                device: r
                    .get::<_, Option<String>>(10)?
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0),
                inode: r
                    .get::<_, Option<String>>(11)?
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0),
                count: r.get(12)?,
                candidates: r.get(13)?,
                generation,
                state,
                valid,
                pending,
                protected,
                retry_thread: matches!(inventory, Some(FailedInventory::BoundThread)),
                receipt,
            },
        );
    }
    // Retained accounting/alias receipts confer no raw resume authority.
    let mut receipts = db.prepare(
        "select key, value from schema_meta where key glob 'retained-accounting:*'
         or key glob 'physical-replica-alias:*'",
    )?;
    let mut rows = receipts.query([])?;
    while let Some(r) = rows.next()? {
        let value: Value = serde_json::from_str(&r.get::<_, String>(1)?)?;
        let mut block = |v: &Value| {
            if let Some(k) = v.as_str()
                && let Some(s) = all.get_mut(k)
            {
                s.protected = true;
                s.retry_thread = false;
            }
        };
        if r.get::<_, String>(0)?.starts_with("retained-") {
            for member in value["members"]
                .as_array()
                .context("invalid retained accounting")?
            {
                block(&member["key"]);
            }
        } else if value["retired"] != true {
            block(&value["owner_key"]);
            block(&value["mirror_key"]);
        }
    }
    for (key, saved) in &mut all {
        if saved.valid
            && let Some(receipt) = &saved.receipt
            && receipt.offset == saved.guards.offset
            && receipt.state_digest != saved.digest
        {
            if selected.is_none()
                && !saved.pending
                && !saved.protected
                && crate::handoff::repaired(db, key, saved, receipt)?
            {
                // This is now a foreign checkpoint. Do not apply the prior
                // inventory, slice flag or native signal ownership to it.
                db.execute(
                    "delete from schema_meta where key=?",
                    [format!("{RECEIPT}{key}")],
                )?;
                saved.receipt = None;
            } else {
                saved.valid = false;
            }
        }
    }
    Ok(all)
}

pub fn valid_owner(state: &State, key: &str, id: Option<&Physical>) -> bool {
    state.valid(key, id)
        || (key.starts_with("codex-usage:fallback:path:")
            && state.root().history_mode == "paginated"
            && state
                .root()
                .identity(id)
                .is_ok_and(|(canonical, _)| state.valid(&canonical, id)))
}

/// Identity evidence may survive the checkpoint and even the parser owner.
/// It can veto adoption but it never grants parser or financial authority.
pub fn physical_owners(db: &Connection) -> Result<HashMap<String, (String, String)>> {
    let mut q =
        db.prepare("select key,value from schema_meta where key glob 'paginated-physical:*'")?;
    let mut rows = q.query([])?;
    let mut owners = HashMap::new();
    while let Some(r) = rows.next()? {
        let name = r.get::<_, String>(0)?;
        let physical = name.strip_prefix("paginated-physical:").context(INVALID)?;
        let value: Value = serde_json::from_str(&r.get::<_, String>(1)?).context(INVALID)?;
        ensure!(
            value["version"] == 1 && value["physical_id"] == physical,
            INVALID
        );
        let key = value["canonical_key"].as_str().context(INVALID)?;
        let logical = value["logical_id"].as_str().context(INVALID)?;
        owners.insert(
            physical.to_string(),
            (key.to_string(), logical.to_ascii_lowercase()),
        );
    }
    Ok(owners)
}

pub fn unbound_sources(db: &Connection) -> Result<HashMap<String, String>> {
    let mut q = db.prepare(
        "select s.source_key, s.path from ledger_sources s
         left join files f on f.file_key=s.source_key where f.file_key is null
         and exists(select 1 from ledger_generations g where g.source_id=s.source_id
         and g.status in ('trusted','staging'))",
    )?;
    let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn verify(db: &Connection, key: &str, old: &Saved, full: bool) -> Result<()> {
    ensure!(
        (old.valid || old.legacy && old.bound) && !old.protected,
        INVALID
    );
    let generation = old.generation.context(INVALID)?;
    let consistent:bool = db.prepare_cached(
        "select
         (select count(*)=?2 and coalesce(min(record_index),0)=0 and coalesce(max(record_index),-1)=?2-1
         from usage_records where file_key=?1) and
         (select count(*)=?3 and coalesce(min(candidate_index),0)=0 and
         coalesce(max(candidate_index),-1)=?3-1
         from transition_candidates where file_key=?1) and
         (select count(*)=?2 and coalesce(min(source_record_index),0)=0 and
         coalesce(max(source_record_index),-1)=?2-1
         from ledger_usage_events where generation_id=?4)
         and exists(select 1 from session_metadata where file_key=?1)",
    )?
        .query_row(rusqlite::params![key,old.count,old.candidates,generation],|r|r.get(0))?;
    ensure!(consistent, INVALID);
    if !full {
        return Ok(());
    }
    let mismatch = db.prepare_cached(
        "select 1 from usage_records u
         join ledger_usage_events e on e.generation_id=? and e.source_record_index=u.record_index
         left join ledger_models m using(model_id)
         left join ledger_contexts c using(context_id)
         left join ledger_projects p using(project_id)
         where u.file_key=? and (
         u.timestamp is not e.timestamp or u.timestamp_us is not e.timestamp_us or u.session_id is not
         e.task_id
         or u.turn_id is not e.turn_id or u.model is not m.model_key or u.parent_thread_id is not
         e.parent_task_id
         or u.usage_role is not e.usage_role or u.cwd is not c.cwd or u.effort is not c.effort
         or u.collaboration_mode is not c.collaboration_mode
         or u.input_tokens is not e.input_tokens or u.output_tokens is not e.output_tokens
         or u.cached_input_tokens is not e.cached_input_tokens or u.total_tokens is not e.total_tokens
         or u.cache_write_input_tokens is not e.cache_write_input_tokens
         or u.reasoning_output_tokens is not e.reasoning_output_tokens
         or (u.parent_thread_id='' and (u.project_key is not p.project_key or u.git_branch is not
         c.git_branch
         or u.git_repository_url is not c.repository_url or u.project_aliases_json is not
         c.project_aliases_json))
         ) limit 1",
    )?
        .query_row((generation,key),|_|Ok(())).optional()?;
    ensure!(mismatch.is_none(), INVALID);
    Ok(())
}

pub fn verify_restoration(
    db: &Connection,
    key: &str,
    mut replay: impl Iterator<Item = Result<crate::parser::Record>>,
) -> Result<usize> {
    let mut q = db.prepare(
        "select timestamp, timestamp_us, session_id, turn_id, model, effort, collaboration_mode,
         project_key, project_aliases_json, cwd, git_repository_url, git_branch, parent_thread_id,
         usage_role,
         input_tokens, cached_input_tokens, cache_write_input_tokens, output_tokens,
         reasoning_output_tokens, total_tokens
         from usage_records where file_key=? order by record_index",
    )?;
    let mut rows = q.query([key])?;
    // An exact opening adds at most one initial delta. Keep both alignments
    // alive until disambiguated (different events can be visually identical).
    let mut offsets = vec![0, 1];
    let mut pair = [replay.next().transpose()?, replay.next().transpose()?];
    while let Some(row) = rows.next()? {
        let mut tokens = [0; 6];
        for (i, n) in tokens.iter_mut().enumerate() {
            *n = row.get(14 + i)?;
        }
        let t = |i| row.get::<_, String>(i);
        let aliases: Vec<String> = serde_json::from_str(&t(8)?).context(INVALID)?;
        let mut possible = Vec::new();
        for shift in offsets {
            let Some(r) = &pair[shift] else {
                continue;
            };
            if r.usage.array() == tokens
                && crate::state::iso(r.time) == t(0)?
                && r.time.timestamp_micros() == row.get::<_, i64>(1)?
                && r.task == t(2)?
                && r.turn == t(3)?
                && r.model == t(4)?
                && r.effort == t(5)?
                && r.mode == t(6)?
                && r.project.key == t(7)?
                && r.project.aliases == aliases
                && r.project.cwd == t(9)?
                && r.project.repository == t(10)?
                && r.project.branch == t(11)?
                && r.parent == t(12)?
                && r.role == t(13)?
            {
                possible.push(shift);
            }
        }
        ensure!(!possible.is_empty(), STALE);
        offsets = possible;
        pair[0] = pair[1].take();
        pair[1] = replay.next().transpose()?;
    }
    Ok(offsets[0])
}
