//! Stored accounting is a separate proof from byte-prefix continuity.
use crate::{
    checkpoint::{INVALID, Saved},
    events::ascii_json,
    inventory::{Physical, sha},
    project::{Parents, Project},
    state::{iso, timestamp},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

pub struct Proof {
    pub binding: Value,
    pub facts: Value,
    pub generation: Option<i64>,
    pub offset: u64,
    pub lineage: String,
    rows: Vec<[u8; 32]>,
}
impl Proof {
    pub fn covers(&self, other: &Self) -> bool {
        self.offset >= other.offset
            && self.lineage == other.lineage
            && self.rows.starts_with(&other.rows)
    }
}

fn canonical(mut value: Value) -> String {
    value.sort_all_objects();
    ascii_json(&value.to_string())
}

// Same ordered financial projection as replica_accounting_proof.fact.
// Path, storage class and mutable project label are not charges.
fn fact(
    r: &rusqlite::Row<'_>,
    index: i64,
    parents: Option<(&mut Parents, &Connection)>,
) -> Result<String> {
    let t = |i| r.get::<_, String>(i);
    let n = |i| r.get::<_, i64>(i);
    let time = timestamp(&Value::String(t(1)?)).context(INVALID)?;
    ensure!(n(0)? == index && n(2)? == time.timestamp_micros(), INVALID);
    let mut p = Project {
        key: t(10)?,
        label: String::new(),
        aliases: serde_json::from_str(&t(11)?)?,
        cwd: t(12)?,
        repository: t(13)?,
        branch: t(14)?,
    };
    let parent = t(4)?;
    if let Some((cache, db)) = parents
        && !parent.is_empty()
        && let Some(project) = cache.resolve(db, &parent)?
    {
        p = p.inherit(&project);
    }
    Ok(canonical(json!([
        iso(time),
        t(3)?,
        parent,
        t(5)?,
        t(6)?,
        t(7)?,
        t(8)?,
        t(9)?,
        p.key,
        p.aliases,
        p.cwd,
        p.repository,
        p.branch,
        "",
        "",
        n(15)?,
        n(16)?,
        n(17)?,
        n(18)?,
        n(19)?,
        n(20)?
    ])))
}

pub fn load(db: &Connection, key: &str, canonical_key: &str, p: &Saved) -> Result<Proof> {
    let id = Physical::parse(Path::new(&p.path)).context(INVALID)?;
    let st = p.state.as_ref().context(INVALID)?;
    ensure!(
        p.receipt
            .as_ref()
            .is_none_or(|m| m.offset != p.guards.offset || m.state_digest == p.digest),
        INVALID
    );
    ensure!(
        st.root_metadata.is_some()
            && st.root().history_mode == "paginated"
            && st.valid(canonical_key, Some(&id))
            && st.root_session_id == p.session
            && !st.history_baseline_pending
            && st.history_gap_ordinal.is_none()
            && st.row_drain == json!({})
            && !p.pending
            && !p.legacy
            && p.device != 0
            && p.inode != 0
            && !p.parsed_at.is_empty()
            && p.guards.offset > 0
            && [&p.guards.head, &p.guards.tail]
                .iter()
                .all(|v| v.len() == 64 && v.bytes().all(|c| c.is_ascii_hexdigit()))
            && (p.error.is_empty() || p.error.contains("paginated_history_replica_")),
        INVALID
    );
    let (raw,root):(String,String)=db.query_row("select state_json,json_extract(state_json,'$.root_metadata')
        from parser_checkpoints join files using(file_key) where file_key=? and files.session_id=parser_checkpoints.session_id",
        [key],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.context(INVALID)?;
    let latest = db
        .query_row(
            "select g.generation_id,g.captured_size,g.head_sha256,g.boundary_sha256,g.record_count
          from ledger_sources s join ledger_generations g using(source_id) where source_key=?
          order by generation_number desc limit 1",
            [key],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()?;
    let mut normalized = Value::Null;
    let generation = latest.as_ref().map(|g| g.0);
    if let Some((id, size, head, tail, count)) = latest {
        ensure!(
            size == p.guards.offset as i64
                && head == p.guards.head
                && tail == p.guards.tail
                && count == p.count
                && p.generation.is_none_or(|g| g == id),
            INVALID
        );
        normalized = json!({"id":id,"offset":size,"count":count,"head":head,"boundary":tail});
    }
    ensure!(
        !db.prepare(
            "select 1 from image_operations where file_key=?1 union all
        select 1 from ledger_image_events where generation_id=?2"
        )?
        .exists(params![key, generation])?,
        INVALID
    );
    let mut q=db.prepare("select record_index,timestamp,timestamp_us,session_id,parent_thread_id,usage_role,
        turn_id,model,effort,collaboration_mode,project_key,project_aliases_json,cwd,git_repository_url,
        git_branch,input_tokens,cached_input_tokens,cache_write_input_tokens,output_tokens,reasoning_output_tokens,
        total_tokens from usage_records where file_key=? order by record_index")?;
    let mut e=db.prepare("select source_record_index,timestamp,timestamp_us,task_id,parent_task_id,usage_role,
        turn_id,model_key,effort,collaboration_mode,project_key,project_aliases_json,cwd,c.repository_url,
        git_branch,input_tokens,cached_input_tokens,cache_write_input_tokens,output_tokens,reasoning_output_tokens,
        total_tokens from ledger_usage_events left join ledger_models using(model_id)
        left join ledger_contexts c using(context_id) left join ledger_projects using(project_id)
        where generation_id=? order by source_record_index")?;
    let mut cache = q.query([key])?;
    let mut events = e.query([generation])?;
    let mut parents = Parents::default();
    let mut rows = Vec::new();
    let mut digest = Sha256::new_with_prefix(b"[");
    let mut resolved = digest.clone();
    while let Some(r) = cache.next()? {
        let i = rows.len() as i64;
        let a = fact(r, i, None)?;
        let b = fact(r, i, Some((&mut parents, db)))?;
        if generation.is_some() {
            ensure!(
                b == fact(events.next()?.context(INVALID)?, i, None)?,
                INVALID
            );
        }
        if i > 0 {
            digest.update(b",");
            resolved.update(b",");
        }
        digest.update(&a);
        resolved.update(&b);
        rows.push(Sha256::digest(format!("{a}{b}")).into());
    }
    ensure!(
        p.count == rows.len() as i64 && events.next()?.is_none(),
        INVALID
    );
    let lineage = sha(canonical(
        json!({"metadata":st.root(),"boundary":st.history_boundary_digest,
        "root":st.root_session_id,"fork":st.root_session_is_fork,"inline_replay":st.root_inline_replay_possible}),
    ));
    let facts = json!({"cache":format!("{:x}",digest.chain_update(b"]").finalize()),
        "normalized":format!("{:x}",resolved.chain_update(b"]").finalize()),"lineage":lineage});
    let binding = json!({"key":key,"offset":p.guards.offset,"head":p.guards.head,"boundary":p.guards.tail,
        "device":p.device,"inode":p.inode,"count":p.count,"parsed_at":p.parsed_at,
        "state":sha(canonical(serde_json::from_str(&raw)?)),"session_id":p.session,"root_json":root,
        "history_boundary":st.history_boundary_digest,"root_session_id":st.root_session_id,
        "root_fork":st.root_session_is_fork,"inline_replay":st.root_inline_replay_possible,"normalized":normalized});
    Ok(Proof {
        binding,
        facts,
        generation,
        offset: p.guards.offset,
        lineage,
        rows,
    })
}
