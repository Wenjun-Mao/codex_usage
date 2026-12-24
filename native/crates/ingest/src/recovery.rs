use crate::{
    checkpoint::{Catalog, INVALID, RECEIPT, Saved},
    events::{Dimensions, Job},
    history::History,
    inventory::{Physical, Source},
    schedule::{EXTRA, guard_bytes},
    store::Store,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde_json::json;
use std::{collections::BTreeSet, path::Path};

/// Only called with a complete stored-fact proof, or after byte-proven
/// ownership adoption. Never materialize an arbitrary latest generation.
pub fn normalize(store: &Store, key: &str, p: &Saved) -> Result<()> {
    let db = store.db;
    let source:i64=db.query_row("insert into ledger_sources(source_key,path,session_dir,storage_state,
        source_device,source_inode,size_bytes,mtime_ns,last_seen_at,missing_since,is_missing,is_stale,stale_reason,error)
        select file_key,path,session_dir,storage_state,source_device,source_inode,size_bytes,mtime_ns,last_seen_at,missing_since,
        is_missing,error!='',error,error from files join parser_checkpoints using(file_key) where file_key=?1
        on conflict(source_key) do update set path=excluded.path,session_dir=excluded.session_dir,
        storage_state=excluded.storage_state,source_device=excluded.source_device,source_inode=excluded.source_inode,
        size_bytes=excluded.size_bytes,mtime_ns=excluded.mtime_ns,last_seen_at=excluded.last_seen_at,
        missing_since=excluded.missing_since,is_missing=excluded.is_missing,is_stale=excluded.is_stale,
        stale_reason=excluded.stale_reason,error=excluded.error returning source_id",
        [key],|r|r.get(0))?;
    let generation=db.query_row("insert into ledger_generations(source_id,generation_key,generation_number,status,
        captured_size,captured_mtime_ns,head_sha256,boundary_sha256,record_count,captured_at,completed_at)
        select ?1,'occurrence:'||n,n,'trusted',?2,(select mtime_ns from ledger_sources where source_id=?1),?3,?4,?5,?6,?6 from
        (select coalesce(max(generation_number),0)+1 n from ledger_generations where source_id=?1)
        returning generation_id",params![source,i64::try_from(p.guards.offset)?,p.guards.head,p.guards.tail,p.count,store.now],|r|r.get(0))?;
    Dimensions::default().materialize(
        db,
        Job {
            audio: Default::default(),
            key: key.into(),
            generation,
            start: 0,
            count: p.count,
            title: p.session.clone(),
        },
    )
}

const WORKSET: [&str; 5] = [
    "usage_records",
    "parser_checkpoints",
    "transition_candidates",
    "session_metadata",
    "files",
];

/// Bind the proved checkpoint *before* normalizing. Otherwise the new
/// generation would describe the donor inode and require another swap.
fn bind_snapshot(db: &Connection, owner: &str, s: &Source) -> Result<()> {
    let size = i64::try_from(s.stamp.size)?;
    let dir = s.dir.to_str().ok_or_else(|| anyhow::anyhow!(INVALID))?;
    let updated = db.execute(
        "update parser_checkpoints set source_device=?,source_inode=? where file_key=?",
        (s.stamp.device.to_string(), s.stamp.inode.to_string(), owner),
    )?;
    ensure!(updated == 1, INVALID);
    let updated = db.execute(
        "update files set path=?,session_dir=?,storage_state=?,size_bytes=?,
        mtime_ns=?,is_missing=0,missing_since=null,error='' where file_key=?",
        (s.name(), dir, s.storage, size, s.stamp.mtime, owner),
    )?;
    ensure!(updated == 1, INVALID);
    let updated = db.execute(
        "update session_metadata set file_path=?,session_dir=?,storage_state=?,
        session_bytes=?4,estimated_sync_bytes=?4+4096,is_missing=0 where file_key=?5",
        (s.name(), dir, s.storage, size, owner),
    )?;
    ensure!(updated == 1, INVALID);
    db.execute(
        "update usage_records set file_path=? where file_key=?",
        (s.name(), owner),
    )?;
    Ok(())
}

/// Financial dominance alone cannot move a parser cursor. Prove every
/// obligation, including every current shorter copy, on the same snapshot.
pub fn adopt(
    store: &Store,
    h: &mut History<'_>,
    old: &Catalog,
    keys: &BTreeSet<String>,
    winner: &str,
    owner: &str,
    id: &str,
) -> Result<bool> {
    let db = store.db;
    let Some(indices) = h.inventory.by_id.get(id) else {
        return Ok(false);
    };
    let p = &old[winner];
    let best = *indices
        .iter()
        .max_by_key(|&&i| {
            let s = &h.inventory.files[i];
            (s.stamp.size, s.name() == p.path, s.storage == "active")
        })
        .unwrap();
    let source = &h.inventory.files[best];
    if source.stamp.device == 0 || source.stamp.inode == 0 {
        return Ok(false);
    }
    if !keys.contains(owner)
        && (old.contains_key(owner)
            || db
                .prepare("select 1 from ledger_sources where source_key=?")?
                .exists([owner])?)
    {
        return Ok(false);
    }
    let cost = keys
        .iter()
        .map(|k| guard_bytes(old[k].guards.offset))
        .sum::<u64>()
        + indices
            .iter()
            .filter(|&&i| i != best)
            .map(|&i| 2 * guard_bytes(h.inventory.files[i].stamp.size))
            .sum::<u64>();
    if cost > EXTRA - h.extra || source.stamp.size < p.guards.offset {
        return Ok(false);
    }
    h.extra += cost;
    h.pins.extend(indices);
    for &i in indices {
        let s = &h.inventory.files[i];
        let n = s.stamp.size;
        if s.id
            .as_ref()
            .is_none_or(|v| !v.logical.eq_ignore_ascii_case(&p.session))
            || (i != best
                && s.windows(n, &mut h.bytes)?.guards(n)
                    != source.windows(n, &mut h.bytes)?.guards(n))
        {
            return Ok(false);
        }
    }
    for k in keys {
        let prior = &old[k];
        let n = prior.guards.offset;
        if Physical::parse(Path::new(&prior.path)).is_none_or(|v| v.physical != id)
            || n > source.stamp.size
            || source.windows(n, &mut h.bytes)?.guards(n) != prior.guards
            || db
                .prepare(
                    "select 1 from schema_meta where key='physical-replica-alias:'||?
                    and json_extract(value,'$.retired') is not 1",
                )?
                .exists([k])?
        {
            return Ok(false);
        }
    }
    if db
        .prepare(
            "select 1 from schema_meta where key glob 'physical-replica-alias:*'
        and json_extract(value,'$.owner_key')=? and json_extract(value,'$.retired') is not 1",
        )?
        .exists([owner])?
    {
        return Ok(false);
    }
    for k in keys {
        let prior = &old[k];
        db.execute("update ledger_generations set status='superseded',completed_at=?
            where source_id=(select source_id from ledger_sources where source_key=?) and status!='superseded'",
            (&store.now,k))?;
        db.execute(
            "delete from schema_meta where key=?",
            [format!("{RECEIPT}{k}")],
        )?;
        if k != owner {
            let alias = json!({"owner_key":owner,"mirror_key":k,"version":1,"retired":true,
                "owner_snapshot":{"path":source.name(),"size_bytes":source.stamp.size,"mtime_ns":source.stamp.mtime,
                    "source_device":source.stamp.device.to_string(),"source_inode":source.stamp.inode.to_string()},
                "prefixes":[{"byte_offset":prior.guards.offset,"head_sha256":prior.guards.head,"boundary_sha256":prior.guards.tail}]});
            db.execute(
                "insert or replace into schema_meta values(?,?)",
                (format!("physical-replica-alias:{k}"), alias),
            )?;
            db.execute("update ledger_sources set is_missing=1,missing_since=?,is_stale=0,error='',stale_reason=''
                where source_key=?",(&store.now,k))?;
            db.execute("insert or ignore into quota_cache select ?,observation_key,observation_json from quota_cache where file_key=?",(owner,k))?;
            db.execute("delete from quota_cache where file_key=?", [k])?;
        }
        if k != winner {
            for table in WORKSET {
                db.execute(&format!("delete from {table} where file_key=?"), [k])?;
            }
        }
    }
    if winner != owner {
        for table in WORKSET {
            db.execute(
                &format!("update {table} set file_key=? where file_key=?"),
                (owner, winner),
            )?;
        }
    }
    bind_snapshot(db, owner, source)?;
    db.execute(
        "insert or ignore into dirty_transition_tasks values(?)",
        [&p.session],
    )?;
    normalize(store, owner, p)?;
    crate::invalidate::descendants(db, &[&p.path, source.name()], owner)?;
    Ok(true)
}
