//! Copy parser-owned history only. Neither storage diagnostics nor cache
//! metadata (including parser authority receipts) can cross this boundary.
use crate::{
    history::{self, Choices, Relation},
    source::Cache,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params_from_iter};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const TABLES:&[(&str,&str)]=&[
    ("files","file_key,path,session_dir,storage_state,size_bytes,mtime_ns,parsed_at,
        last_seen_at,missing_since,is_missing,session_id,error"),
    ("usage_records","file_key,file_path,record_index,timestamp,timestamp_us,session_id,
        turn_id,model,effort,collaboration_mode,project_key,project_label,project_aliases_json,
        cwd,git_repository_url,git_branch,parent_thread_id,usage_role,input_tokens,
        cached_input_tokens,cache_write_input_tokens,output_tokens,reasoning_output_tokens,total_tokens"),
    ("session_metadata","file_key,file_path,session_dir,storage_state,is_missing,session_id,cwd,
        project_key,project_label,project_aliases_json,git_repository_url,git_branch,memory_mode,
        has_base_instructions,session_bytes,estimated_sync_bytes"),
    ("parser_checkpoints","file_key,byte_offset,next_record_index,next_candidate_index,source_device,
        source_inode,head_sha256,boundary_sha256,session_id,state_json"),
    ("transition_candidates","file_key,candidate_index,timestamp,timestamp_us,thread_id,raw_path,source"),
    ("image_operations","file_key,tool_call_id,timestamp,timestamp_us,task_id,root_task_id,
        usage_role,turn_id,project_key,project_label,kind,outcome,output_count,output_width,
        output_height,output_format,quality,evidence_json,usage_json")
];

fn copy(db: &Connection, from: &Connection, key: &str) -> Result<()> {
    for &(table, columns) in TABLES {
        if table == "image_operations" && !history::images(from)? {
            continue;
        }
        let placeholders = vec!["?"; columns.split(',').count()].join(",");
        let mut select =
            from.prepare_cached(&format!("select {columns} from {table} where file_key=?"))?;
        let mut insert = db.prepare_cached(&format!(
            "insert into {table}({columns}) values({placeholders})"
        ))?;
        let mut rows = select.query([key])?;
        let mut count = 0usize;
        while let Some(row) = rows.next()? {
            let cells = (0..row.as_ref().column_count())
                .map(|i| row.get_ref(i).map(rusqlite::types::ToSqlOutput::Borrowed))
                .collect::<rusqlite::Result<Vec<_>>>()?;
            insert.execute(params_from_iter(cells))?;
            count += 1;
        }
        if table == "files" {
            ensure!(count == 1, "invalid legacy generation")
        }
    }
    Ok(())
}

fn clear(db: &Connection, key: &str) -> Result<()> {
    for &(table, _) in TABLES.iter().rev() {
        db.prepare_cached(&format!("delete from {table} where file_key=?"))?
            .execute([key])?;
    }
    db.execute(
        "delete from schema_meta where key in ('native-language-v1:'||?1,
            'history-upgrade:'||?1,'native-upgrade:'||?1)",
        [key],
    )?;
    Ok(())
}

pub struct Change {
    pub cache: usize,
    pub replace: bool,
}
pub type Changes = BTreeMap<String, Change>;

// The Python importer committed parser rows and completed receipts before
// attempting publication. An interrupted import must not look like a warm
// no-op. Only reconnect an exact parser copy, never a retained replica or
// native checkpoint that happens to share a key.
pub fn recover(db: &Connection, caches: &[Cache], changes: &mut Changes) -> Result<()> {
    if caches.is_empty() {
        return Ok(());
    }
    let mut pending=db.prepare("select f.file_key from files f join parser_checkpoints p using(file_key)
        left join ledger_sources s on s.source_key=f.file_key
        left join ledger_generations g on g.source_id=s.source_id and g.status='trusted'
        where not f.is_missing and coalesce(f.error,'')=''
        and not exists(select 1 from schema_meta where key='native-language-v1:'||f.file_key)
        and (g.generation_id is null or g.captured_size!=p.byte_offset
            or g.head_sha256!=p.head_sha256 or g.boundary_sha256!=p.boundary_sha256
            or g.record_count!=(select count(*) from usage_records where file_key=f.file_key)
            or g.record_count!=(select count(*) from ledger_usage_events where generation_id=g.generation_id)
            or (select count(*) from image_operations where file_key=f.file_key)!=
               (select count(*) from ledger_image_events where generation_id=g.generation_id))")?;
    for key in pending.query_map([], |r| r.get::<_, String>(0))? {
        let key = key?;
        if changes.contains_key(&key) {
            continue;
        }
        for (cache, src) in caches.iter().enumerate() {
            if same_copy(db, &src.db, &key)? {
                changes.insert(
                    key,
                    Change {
                        cache,
                        replace: false,
                    },
                );
                break;
            }
        }
    }
    Ok(())
}

fn same_copy(db: &Connection, src: &Connection, key: &str) -> Result<bool> {
    for &(table, columns) in TABLES {
        if table == "image_operations" && !history::images(src)? {
            return Ok(!db
                .prepare_cached("select 1 from image_operations where file_key=?")?
                .exists([key])?);
        }
        let order = match table {
            "usage_records" => "record_index",
            "transition_candidates" => "candidate_index",
            "image_operations" => "tool_call_id",
            _ => "file_key",
        };
        let sql = format!("select {columns} from {table} where file_key=? order by {order}");
        let mut a = db.prepare_cached(&sql)?;
        let mut b = src.prepare_cached(&sql)?;
        let mut left = a.query([key])?;
        let mut right = b.query([key])?;
        loop {
            match (left.next()?, right.next()?) {
                (None, None) => break,
                (Some(l), Some(r)) => {
                    for i in 0..l.as_ref().column_count() {
                        if l.get_ref(i)? != r.get_ref(i)? {
                            return Ok(false);
                        }
                    }
                }
                _ => return Ok(false),
            }
        }
    }
    Ok(true)
}

pub fn merge(
    db: &Connection,
    cache: &Cache,
    index: usize,
    choices: &Choices,
    changes: &mut Changes,
) -> Result<Value> {
    let (mut imported, mut replaced, mut skipped) = (0usize, 0usize, 0usize);
    let mut exists = db.prepare_cached("select 1 from files where file_key=?")?;
    for key in history::keys(&cache.db)? {
        let selected = choices.get(&key);
        if selected.is_some_and(|p| p != &cache.path) {
            skipped += 1;
            continue;
        }
        let mut replace = false;
        if exists.exists([&key])? {
            if selected.is_none() {
                match history::compare(db, &cache.db, &key)? {
                    Relation::SameOrPrefix => {
                        skipped += 1;
                        continue;
                    }
                    Relation::Conflict => anyhow::bail!("unresolved migration conflict"),
                    Relation::Extends => (),
                }
            } else {
                replace = true;
            }
            clear(db, &key)?;
            replaced += 1;
        } else {
            ensure!(
                !db.prepare_cached(
                    "select 1 from ledger_sources join ledger_generations using(source_id)
                where source_key=? and status in ('trusted','staging')"
                )?
                .exists([&key])?,
                "legacy generation would overwrite retained history"
            );
            imported += 1;
        }
        copy(db, &cache.db, &key)?;
        changes.insert(
            key,
            Change {
                cache: index,
                replace,
            },
        );
    }
    Ok(json!({"imported":imported,"replaced":replaced,"skipped":skipped}))
}
