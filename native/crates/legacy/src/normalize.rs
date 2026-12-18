//! Mirror the selected workset, in key order, before committing any audit.
use crate::{
    events::Events,
    guards::{Guard, Pin},
    images,
    merge::Changes,
    transitions,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

struct Prior {
    generation: i64,
    guard: Guard,
    count: i64,
    same_file: bool,
}

fn prior(db: &Connection, key: &str) -> Result<Option<Prior>> {
    Ok(db
        .prepare_cached(
            "select g.generation_id,g.captured_size,g.head_sha256,g.boundary_sha256,
        g.record_count,coalesce(s.source_inode=p.source_inode and s.source_device=p.source_device,0)
        from ledger_sources s join ledger_generations g using(source_id)
        left join parser_checkpoints p on p.file_key=s.source_key
        where s.source_key=? and g.status='trusted'",
        )?
        .query_row([key], |r| {
            Ok(Prior {
                generation: r.get(0)?,
                guard: Guard {
                    offset: r.get(1)?,
                    head: r.get(2)?,
                    boundary: r.get(3)?,
                },
                count: r.get(4)?,
                same_file: r.get(5)?,
            })
        })
        .optional()?)
}

fn source(db: &Connection, key: &str) -> Result<i64> {
    Ok(db.prepare_cached("with work as (
        select f.*,coalesce(nullif(p.source_device,''),'0') device, coalesce(nullif(p.source_inode,''),'0') inode,
            coalesce(nullif(f.error,''),case when json_valid(p.state_json) then
               case when json_type(p.state_json,'$.history_gap_ordinal')='integer' then
               'paginated_history_opening_counter_unavailable' end end,'') reason
        from files f left join parser_checkpoints p using(file_key) where f.file_key=?)
        insert into ledger_sources(source_key,path,session_dir,storage_state,source_device,source_inode,
            size_bytes,mtime_ns,last_seen_at,missing_since,is_missing,is_stale,stale_reason,error)
        select file_key,path,session_dir,storage_state,device,inode,size_bytes,mtime_ns,last_seen_at,
            nullif(missing_since,''),is_missing,reason!='',reason,reason from work where true
        on conflict(source_key) do update set path=excluded.path,session_dir=excluded.session_dir,
            storage_state=excluded.storage_state,source_device=excluded.source_device,
            source_inode=excluded.source_inode,size_bytes=excluded.size_bytes,mtime_ns=excluded.mtime_ns,
            last_seen_at=excluded.last_seen_at,missing_since=excluded.missing_since,
            is_missing=excluded.is_missing,is_stale=excluded.is_stale,stale_reason=excluded.stale_reason,
            error=excluded.error returning source_id")?.query_row([key],|r|r.get(0))?)
}

fn new_generation(db: &Connection, key: &str, id: i64, count: i64, now: &str) -> Result<i64> {
    // Do not repurpose file-keyed timing evidence for a different occurrence.
    for table in [
        "speed_cache_facts",
        "speed_cache_tools",
        "speed_cache_uncertain_tools",
        "speed_cache_dirty",
    ] {
        db.prepare_cached(&format!("delete from {table} where file_key=?"))?
            .execute([key])?;
    }
    db.prepare_cached(
        "update ledger_generations set status='superseded',completed_at=?
        where source_id=? and status='trusted'",
    )?
    .execute((now, id))?;
    Ok(db.prepare_cached("with next(n) as (select coalesce(max(generation_number),0)+1
        from ledger_generations where source_id=?1)
        insert into ledger_generations(source_id,generation_key,generation_number,status,captured_size,
            captured_mtime_ns,head_sha256,boundary_sha256,record_count,captured_at,completed_at)
        select ?1,'occurrence:'||n,n,'trusted',byte_offset,mtime_ns,head_sha256,boundary_sha256,?2,?3,?3
        from files join parser_checkpoints using(file_key),next where file_key=?4 returning generation_id")?
        .query_row((id,count,now,key),|r|r.get(0))?)
}

struct Job {
    generation: i64,
    start: i64,
    count: i64,
}

fn install(db: &Connection, key: &str, old: Option<Prior>, append: bool, pin: &Pin) -> Result<Job> {
    let id = source(db, key)?;
    let count = db
        .prepare_cached("select count(*) from usage_records where file_key=?")?
        .query_row([key], |r| r.get::<_, i64>(0))?;
    let now = chrono::Utc::now().to_rfc3339();
    if let Some(old) = old
        && old.same_file
        && append
        && old.guard.offset <= pin.guard.offset
        && old.count <= count
    {
        let generation = old.generation;
        db.prepare_cached(
            "update ledger_generations set captured_size=?,captured_mtime_ns=(
            select mtime_ns from files where file_key=?),head_sha256=?,boundary_sha256=?,
            record_count=?,completed_at=? where generation_id=?",
        )?
        .execute(params![
            pin.guard.offset,
            key,
            pin.guard.head,
            pin.guard.boundary,
            count,
            now,
            generation
        ])?;
        let complete:bool=db.prepare_cached("select count(*)=?1 and coalesce(min(source_record_index),0)=0
            and coalesce(max(source_record_index),-1)=?1-1 from ledger_usage_events where generation_id=?2")?
            .query_row((old.count,generation),|r|r.get(0))?;
        if !complete {
            db.execute(
                "delete from ledger_usage_events where generation_id=?",
                [generation],
            )?;
        }
        db.execute(
            "delete from ledger_image_events where generation_id=?",
            [generation],
        )?;
        return Ok(Job {
            generation,
            start: if complete { old.count } else { 0 },
            count,
        });
    }
    let generation = new_generation(db, key, id, count, &now)?;
    Ok(Job {
        generation,
        start: 0,
        count,
    })
}

fn settle_speed(db: &Connection) -> Result<()> {
    let mut stmt=db.prepare("select distinct f.response_id from ledger_speed_facts f
        join ledger_generations g using(generation_id) join ledger_speed_identities i using(response_id)
        where g.status!='trusted' and (i.conflict or i.generation_id=g.generation_id)")?;
    let ids = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut changed = false;
    for id in ids {
        let current = db.query_row(
            "select generation_id,record_index,conflict from ledger_speed_identities
            where response_id=?",
            [&id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            },
        )?;
        let next = db
            .prepare_cached(
                "select generation_id,record_index,min(signature) over()!=max(signature) over()
            from ledger_speed_facts join ledger_generations using(generation_id)
            where response_id=? and status='trusted' order by generation_id,record_index limit 1",
            )?
            .query_row([&id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?;
        if next == Some(current) {
            continue;
        }
        db.execute(
            "delete from ledger_speed_identities where response_id=?",
            [&id],
        )?;
        if let Some((generation, index, conflict)) = next {
            db.execute(
                "insert into ledger_speed_identities values(?,?,?,?)",
                (id, generation, index, conflict),
            )?;
        }
        changed = true;
    }
    if changed {
        db.execute_batch(
            "update ledger_meta set value=value+1 where key='speed_revision';
            delete from speed_report_cache; delete from speed_html_cache;",
        )?;
    }
    Ok(())
}

pub fn sync(
    root: &Path,
    db: &Connection,
    changes: &Changes,
    active: &mut Option<usize>,
) -> Result<(bool, Vec<(usize, Pin)>)> {
    let mut jobs = std::collections::BTreeMap::new();
    let mut pins = vec![];
    let mut changed = false;
    for (key, change) in changes {
        *active = Some(change.cache);
        let old = prior(db, key)?;
        let Some((pin, retains)) = Pin::load(root, db, key, old.as_ref().map(|p| &p.guard))? else {
            ensure!(
                old.is_none(),
                "unverified cache cannot replace trusted history"
            );
            let id = source(db, key)?;
            let removed=db.execute("delete from ledger_sources where source_id=? and is_missing=1
                and not exists(select 1 from ledger_generations where source_id=ledger_sources.source_id)",[id])?;
            changed |= removed == 0;
            continue;
        };
        let job = install(db, key, old, !change.replace && retains, &pin)?;
        jobs.insert(key.clone(), job);
        pins.push((change.cache, pin));
        changed = true;
    }
    let upgrade = !db
        .prepare(
            "select 1 from ledger_meta where key='normalized_ownership_version' and value='3'",
        )?
        .exists([])?;
    if upgrade {
        let mut stmt = db.prepare(
            "select source_key,generation_id,record_count from ledger_sources
            join ledger_generations using(source_id) where status='trusted'",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            jobs.insert(
                r.get(0)?,
                Job {
                    generation: r.get(1)?,
                    start: 0,
                    count: r.get(2)?,
                },
            );
        }
        for table in ["ledger_usage_events", "ledger_image_events"] {
            db.execute(
                &format!(
                    "delete from {table} where generation_id in (select generation_id
                from ledger_generations where status='trusted')"
                ),
                [],
            )?;
        }
        db.execute(
            "insert or replace into ledger_meta values('normalized_ownership_version','3')",
            [],
        )?;
        changed = true;
    }
    let mut events = Events::default();
    for (key, job) in jobs {
        *active = changes.get(&key).map(|c| c.cache);
        events
            .write(db, &key, job.generation, job.start, job.count)
            .context("cannot normalize legacy usage")?;
        images::publish(db, &key, job.generation)?;
    }
    changed |= transitions::sync(db)?;
    if changed {
        settle_speed(db)?;
    }
    Ok((changed, pins))
}
