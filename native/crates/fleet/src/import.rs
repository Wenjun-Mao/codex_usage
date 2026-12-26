use crate::{audio::Audio, validate::Fact, wire::*};
use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{HashMap, HashSet};

type Keys = HashMap<String, String>;

pub(crate) fn shared_projects(db: &Connection) -> Result<Keys> {
    let mut stmt =
        db.prepare("select project_key from ledger_projects where repository_url!=''")?;
    let keys = stmt.query_map([], |r| r.get::<_, String>(0))?;
    let mut shared = Keys::new();
    for key in keys {
        let key = key?;
        ensure!(
            shared.insert(project_key(&key), key).is_none(),
            "ambiguous project identity"
        );
    }
    Ok(shared)
}

fn task(s: &str) -> String {
    if s.is_empty() {
        String::new()
    } else {
        format!("fleet:{s}")
    }
}

#[derive(Default)]
struct Mapping(HashMap<i64, i64>);
impl Mapping {
    fn assign(&mut self, old: i64, new: i64) -> Result<()> {
        ensure!(self.0.insert(old, new).is_none(), "duplicate host identity");
        Ok(())
    }
    fn get(&self, id: i64) -> Result<i64> {
        self.0.get(&id).copied().context("missing host identity")
    }
}

pub(crate) fn import(
    db: &Connection,
    host: &str,
    t: Tables,
    audio: Option<Audio>,
    shared: &Keys,
) -> Result<()> {
    let mapped = |key: String| shared.get(&key).cloned().unwrap_or(key);
    let aliases = |raw: &str| -> Result<String> {
        let values: Vec<String> = serde_json::from_str(raw)?;
        encode(&values.into_iter().map(mapped).collect::<Vec<_>>(), true)
    };
    let mut sources = Mapping::default();
    let mut generations = Mapping::default();
    let mut projects = Mapping::default();
    let mut models = Mapping::default();
    let mut contexts = Mapping::default();
    let mut tasks = HashSet::new();
    for Source(id, storage, size, seen, missing, stale) in t.source {
        let key = format!("fleet:{host}:{id}");
        db.prepare_cached(
            "insert into ledger_sources(source_key,path,session_dir,storage_state,source_device,
            source_inode,size_bytes,mtime_ns,last_seen_at,is_missing,is_stale,stale_reason,error)
            values (?1,?1,'',?2,'','',?3,0,?4,?5,?6,'','')",
        )?
        .execute(params![key, storage, size, seen, missing, stale])?;
        sources.assign(id, db.last_insert_rowid())?;
    }
    for Generation(id, source, status, size, count, at, end) in t.generation {
        db.prepare_cached("insert into ledger_generations(source_id,generation_key,generation_number,status,
            captured_size,captured_mtime_ns,head_sha256,boundary_sha256,record_count,captured_at,completed_at)
            values (?1,?2,?3,?2,?4,0,'','',?5,?6,?7)")?
            .execute(params![sources.get(source)?,status,if status=="trusted"{1}else{2},size,count,at,end])?;
        generations.assign(id, db.last_insert_rowid())?;
    }
    // Only the classification belongs in a report snapshot. Keep the peer's
    // stale/missing flags and never manufacture a resumable checkpoint.
    for id in t.opening_gap_generations_v1 {
        let changed = db
            .prepare_cached(
                "update ledger_sources set stale_reason=?1 where source_id=(
             select source_id from ledger_generations where generation_id=?2 and status='trusted')",
            )?
            .execute(params![opening::REASON, generations.get(id)?])?;
        ensure!(changed == 1, "unbound opening gap");
    }
    let mut unique = HashSet::new();
    for Project(id, key, name, keys, repo) in t.project {
        let key = mapped(key);
        ensure!(unique.insert(key.clone()), "duplicate project");
        let existing = db
            .query_row(
                "select project_id from ledger_projects where project_key=?",
                [&key],
                |r| r.get(0),
            )
            .optional()?;
        let pid = if let Some(pid) = existing {
            pid
        } else {
            db.execute("insert into ledger_projects(project_key,label,aliases_json,repository_url) values (?,?,?,?)",
                params![key,name,aliases(&keys)?,if repo{key.as_str()}else{""}])?;
            db.last_insert_rowid()
        };
        projects.assign(id, pid)?;
    }
    if let Some(audio) = audio {
        usage_ledger::audio::install(db)?;
        let mut insert = db.prepare(
            "insert into ledger_audio_events(generation_id,call_hash,owner_hash,receipt_hash,
             timestamp_us,project_id,kind,outcome,requested_ms,elapsed_ms,wav_bytes,allow_estimate)
             values (?,?,?,?,?,?,?,?,?,?,?,?)",
        )?;
        for AudioEvent(
            gid,
            call,
            owner,
            receipt,
            at,
            pid,
            kind,
            outcome,
            request,
            elapsed,
            wav,
            flag,
        ) in audio.events
        {
            insert.execute(params![
                generations.get(gid)?,
                call,
                owner,
                receipt,
                at,
                projects.get(pid)?,
                kind,
                outcome,
                request,
                elapsed,
                wav,
                flag
            ])?;
        }
    }
    unique.clear();
    for Model(id, key) in t.model {
        ensure!(unique.insert(key.clone()), "duplicate model");
        db.execute(
            "insert into ledger_models(model_key) values (?) on conflict(model_key) do nothing",
            [&key],
        )?;
        models.assign(
            id,
            db.query_row(
                "select model_id from ledger_models where model_key=?",
                [key],
                |r| r.get(0),
            )?,
        )?;
    }
    for Task(id, parent, role, pid, first, last) in t.task {
        db.prepare_cached(
            "insert into ledger_tasks(task_id,parent_task_id,usage_role,title,project_id,cwd,
            first_seen_at,last_seen_at) values (?,?,?,'',?,'',?,?)",
        )?
        .execute(params![
            task(&id),
            task(&parent),
            role,
            pid.map(|id| projects.get(id)).transpose()?,
            first,
            last
        ])?;
        tasks.insert(id);
    }
    for Context(id, pid, effort, mode, keys, repo) in t.context {
        db.prepare_cached(
            "insert into ledger_contexts(context_key,project_id,cwd,repository_url,git_branch,
            effort,collaboration_mode,project_aliases_json) values (?,?,'',?,'',?,?,?)",
        )?
        .execute(params![
            format!("fleet:{host}:{id}"),
            projects.get(pid)?,
            if repo { "remote-repository" } else { "" },
            effort,
            mode,
            aliases(&keys)?
        ])?;
        contexts.assign(id, db.last_insert_rowid())?;
    }
    let mut usage=db.prepare("insert into ledger_usage_events(generation_id,source_record_index,timestamp,
        timestamp_us,task_id,turn_id,model_id,context_id,parent_task_id,usage_role,input_tokens,cached_input_tokens,
        cache_write_input_tokens,output_tokens,reasoning_output_tokens,total_tokens) values (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")?;
    for Usage(
        gid,
        index,
        stamp,
        us,
        tid,
        turn,
        mid,
        cid,
        parent,
        role,
        input,
        cached,
        write,
        output,
        reasoning,
        total,
    ) in t.usage
    {
        ensure!(tasks.contains(&tid), "unknown host task");
        usage.execute(params![
            generations.get(gid)?,
            index,
            stamp,
            us,
            task(&tid),
            turn,
            models.get(mid)?,
            contexts.get(cid)?,
            task(&parent),
            role,
            input,
            cached,
            write,
            output,
            reasoning,
            total
        ])?;
    }
    let mut image=db.prepare("insert into ledger_image_events(generation_id,tool_call_id,timestamp,timestamp_us,
        task_id,root_task_id,usage_role,turn_id,project_id,kind,outcome,output_count,output_width,output_height,
        output_format,quality,model_family,model_variant,model_raw_identity,evidence_json,usage_json)
        values (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")?;
    for Image(
        gid,
        call,
        stamp,
        us,
        tid,
        root,
        role,
        turn,
        pid,
        kind,
        outcome,
        n,
        width,
        height,
        format,
        quality,
        family,
        variant,
        raw,
        evidence,
        counts,
    ) in t.image
    {
        ensure!(tasks.contains(&tid), "unknown image task");
        image.execute(params![
            generations.get(gid)?,
            call,
            stamp,
            us,
            task(&tid),
            task(&root),
            role,
            turn,
            projects.get(pid)?,
            kind,
            outcome,
            n,
            width,
            height,
            format,
            quality,
            family,
            variant,
            raw,
            evidence,
            counts
        ])?;
    }
    let mut speed = db.prepare(
        "insert into ledger_speed_facts(generation_id,record_index,response_id,timestamp_us,
        evidence_json,signature,reason) values (?,?,?,?,?,?,?)",
    )?;
    for Speed(gid, index, response, us, payload, signature, reason) in t.speed {
        let mut fact: Fact = serde_json::from_str(&payload)?;
        fact.task_id = task(&fact.task_id);
        speed.execute(params![
            generations.get(gid)?,
            index,
            response,
            us,
            encode(&fact, true)?,
            signature,
            reason
        ])?;
    }
    let mut identities=db.prepare("insert into ledger_speed_identities(response_id,generation_id,record_index,conflict) values (?,?,?,?)")?;
    for SpeedIdentity(response, gid, index, conflict) in t.speed_identity {
        identities.execute(params![response, generations.get(gid)?, index, conflict])?;
    }
    for Recovery(gid, offset, status, reason, latest) in t.speed_recovery {
        db.prepare_cached("insert into speed_recovery(generation_id,target_offset,status,reason,latest_us) values (?,?,?,?,?)")?
            .execute(params![generations.get(gid)?,offset,status,reason,latest])?;
    }
    for Transition(owner, from, sl, to, tl, at, confidence, ids) in t.transition {
        let ids: Vec<String> = serde_json::from_str(&ids)?;
        db.execute("insert into ledger_transitions(owner_task_id,source_key,source_label,target_key,target_label,
            effective_from,confidence,evidence_json,task_ids_json) values (?,?,?,?,?,?,?,'[]',?)",
            params![task(&owner),mapped(from),sl,mapped(to),tl,at,confidence,
                encode(&ids.iter().map(|s|task(s)).collect::<Vec<_>>(),true)?])?;
    }
    Ok(())
}
