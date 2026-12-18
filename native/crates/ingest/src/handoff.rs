//! Evidence produced by the released schema-7 writer. A handoff may
//! supersede a native hint, but not the parser or ledger integrity checks.
use crate::{
    checkpoint::{self, Catalog, Receipt, Saved},
    events::ascii_json,
    history::History,
    inventory::{Physical, Stamp, sha},
};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;
use std::path::Path;

const REPLICAS: &str = "paginated-replica:";
const LOCAL: &str = "native-replica-stamps:";

pub enum FailedInventory {
    Placeholder,
    BoundThread,
}

/// The released writer sets parsed_at even if resolving a page failed
/// before it got a parser owner. Such a row may compete for a fresh header
/// read, never resume at an offset. Reject even superseded generations.
pub fn failed_inventory(
    db: &Connection,
    key: &str,
    path: &str,
    error: &str,
) -> Result<Option<FailedInventory>> {
    let unavailable = error == "PaginatedHistoryError: paginated_history_source_unavailable";
    if !unavailable && error != "PaginatedHistoryError: paginated_history_source_changed" {
        return Ok(None);
    }
    let Some(id) = Physical::parse(Path::new(path)) else {
        return Ok(None);
    };
    // A thread UUID, unlike the fallback path hash, is an identity claim.
    // Keep the path bound while a complete parse proves the same owner.
    let canonical = id.logical != id.physical && key == format!("codex-usage:page:{}", id.physical);
    let fallback = key == crate::inventory::fallback_key(path);
    let kind = if canonical || fallback {
        FailedInventory::Placeholder
    } else if unavailable && id.logical == id.physical && key == id.logical {
        FailedInventory::BoundThread
    } else {
        return Ok(None);
    };
    // After promoting a failed fallback to its actual key, 2.14 can leave
    // just the missing files row. It has no path ownership or parse offset.
    // Never infer this from the diagnostic alone or waive a fact check.
    let retired_fallback = unavailable && fallback;
    Ok(db
        .prepare_cached(
            "select 1 from files f left join ledger_sources s on s.source_key=f.file_key
         where f.file_key=?1 and f.session_id is null
         and ((f.path=s.path and s.is_stale=1 and s.error=f.error and s.stale_reason=f.error)
              or (?2 and f.is_missing=1 and s.source_id is null))
         and not exists(select 1 from ledger_generations g where g.source_id=s.source_id)
         and not exists(select 1 from usage_records where file_key=?1)
         and not exists(select 1 from session_metadata where file_key=?1)
         and not exists(select 1 from transition_candidates where file_key=?1)
         and not exists(select 1 from image_operations where file_key=?1)
         and not exists(select 1 from quota_cache where file_key=?1)
         and not exists(select 1 from speed_cache_facts where file_key=?1)
         and not exists(select 1 from speed_cache_tools where file_key=?1)
         and not exists(select 1 from speed_cache_uncertain_tools where file_key=?1)",
        )?
        .exists((key, retired_fallback))?
        .then_some(kind))
}

// v2.14.0 session_replica_selection._signature uses Python json.dumps
// spacing and ASCII escapes. Only a single canonical parser owner (empty
// list of additional retained prefixes) can take this fast path.
fn signature(path: &str, members: &[(String, Stamp)]) -> Result<String> {
    let quote = |s: &str| serde_json::to_string(s).map(|v| ascii_json(&v));
    let mut sorted: Vec<_> = members.iter().collect();
    sorted.sort_by_key(|(s, _)| s);
    let mut rows = Vec::with_capacity(members.len());
    for (name, s) in sorted {
        rows.push(format!(
            "[{}, {}, {}, {}, {}]",
            quote(name)?,
            s.size,
            s.mtime,
            s.device,
            s.inode
        ));
    }
    Ok(sha(format!(
        "[1, {}, [{}], []]",
        quote(path)?,
        rows.join(", ")
    )))
}

pub fn publish_replicas(
    db: &Connection,
    key: &str,
    path: &str,
    members: &[(String, Stamp)],
) -> Result<()> {
    if members.len() > 1 {
        let digest = signature(path, members)?;
        db.prepare_cached("insert or replace into schema_meta values(?,?)")?
            .execute((format!("{REPLICAS}{key}"), digest))?;
    } else {
        db.prepare_cached("delete from schema_meta where key=?")?
            .execute([format!("{REPLICAS}{key}")])?;
    }
    db.prepare_cached("delete from schema_meta where key=?")?
        .execute([format!("{LOCAL}{key}")])?;
    Ok(())
}

/// Import only the stat-bound mirror hint. Never publish a native-language
/// marker for a foreign capture: that marker also controls signal recovery.
pub fn import_replicas(db: &Connection, old: &mut Catalog, h: &mut History<'_>) -> Result<()> {
    if !h.inventory.by_id.values().any(|v| v.len() > 1) {
        return Ok(());
    }
    let mut q = db.prepare("select value from schema_meta where key=?")?;
    let mut record = db.prepare("insert or replace into schema_meta values(?,?)")?;
    for (key, p) in old {
        if !p.valid
            || p.protected
            || p.pending
            || p.missing
            || !p.error.is_empty()
            || p.guards.offset != p.size
            || p.state
                .as_ref()
                .is_none_or(|s| s.root().history_mode != "paginated")
        {
            continue;
        }
        let Some(id) = Physical::parse(Path::new(&p.path)) else {
            continue;
        };
        let Some(indices) = h.inventory.by_id.get(&id.physical).filter(|v| v.len() > 1) else {
            continue;
        };
        let sources = || indices.iter().map(|&i| &h.inventory.files[i]);
        if !sources().any(|s| {
            s.name() == p.path
                && s.stamp.size == p.size
                && s.stamp.mtime == p.mtime
                && s.stamp.device == p.device
                && s.stamp.inode == p.inode
        }) || sources().any(|s| {
            s.id.as_ref().is_none_or(|i| i.logical != id.logical)
                || s.stamp.size > p.size
                || s.stamp.device == 0
                || s.stamp.inode == 0
        }) {
            continue;
        }
        let members: Vec<_> = sources().map(|s| (s.name().to_string(), s.stamp)).collect();
        let local = p.receipt.as_ref().filter(|m| m.offset == p.guards.offset);
        if local.is_some_and(|m| m.more || m.members == members) {
            continue;
        }
        let Some(expected) = q
            .query_row([format!("{REPLICAS}{key}")], |r| r.get::<_, String>(0))
            .optional()?
        else {
            continue;
        };
        if signature(&p.path, &members)? != expected {
            continue;
        }
        // A foreign signature has no ctime. It must not override stronger
        // evidence of a rewrite of an otherwise unchanged member.
        if let Some(m) = local
            && m.members.iter().any(|(name, stamp)| {
                members.iter().any(|(n, s)| {
                    name == n
                        && stamp.ctime != s.ctime
                        && *stamp
                            == Stamp {
                                ctime: stamp.ctime,
                                ..*s
                            }
                })
            })
        {
            continue;
        }
        let receipt_key = format!("{LOCAL}{key}");
        let binding = format!("{expected}:{}", sha(serde_json::to_vec(&members)?));
        let seen = q
            .query_row([&receipt_key], |r| r.get::<_, String>(0))
            .optional()?;
        if seen
            .as_ref()
            .is_some_and(|s| s.starts_with(&expected) && s != &binding)
        {
            continue;
        }
        if seen.as_ref() != Some(&binding) {
            record.execute((receipt_key, binding))?;
        }
        h.pins.extend(indices);
        p.receipt = Some(Receipt {
            generation: p.generation,
            more: false,
            members,
            offset: p.guards.offset,
            state_digest: p.digest.clone(),
        });
    }
    Ok(())
}

/// Accept only the exact released wrappers for recoverable replica errors.
/// Never reinterpret a generic "stale" string as permission to resume.
pub fn retry_replica(p: &Saved) -> bool {
    let error = p.error.as_str();
    if error
        == "stale append checkpoint: PaginatedHistoryError: paginated_history_replica_source_changed"
    {
        // A failed stability check is not proof of checkpoint corruption.
        // Keep the error set: the planner must recheck the group and facts.
        return p.valid
            && p.state
                .as_ref()
                .is_some_and(|s| s.root().history_mode == "paginated");
    }
    let inner = error
        .strip_prefix("stale append checkpoint: ")
        .unwrap_or(error);
    matches!(
        inner.strip_prefix("PaginatedHistoryError: "),
        Some(crate::plan::SHORT | crate::plan::REPLICA)
    )
}

pub fn repaired(db: &Connection, key: &str, p: &Saved, hint: &Receipt) -> Result<bool> {
    let Some(generation) = p.generation else {
        return Ok(false);
    };
    if hint.generation == Some(generation) {
        return Ok(false);
    }
    let Some(state) = p.state.as_ref() else {
        return Ok(false);
    };
    let previous = db
        .prepare_cached(
            "select prior.generation_id,prior.record_count,prior.captured_size,prior.head_sha256,
         prior.boundary_sha256,meta.value
         from ledger_generations active join ledger_generations prior
         on prior.source_id=active.source_id and prior.generation_number=active.generation_number-1
         join ledger_meta meta on meta.key='source-rebuild:'||prior.generation_id
         where active.generation_id=? and active.status='trusted' and prior.status='superseded'",
        )?
        .query_row([generation], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .optional()?;
    let Some((id, count, size, head, tail, raw)) = previous else {
        return Ok(false);
    };
    let Ok(proof) = serde_json::from_str::<Value>(&raw) else {
        return Ok(false);
    };
    let old = &proof["previous"];
    if hint.generation.is_some_and(|g| g != id)
        || proof["version"] != 1
        || proof["source_key"] != key
        || proof["replacement_key"] != key
        || old["generation_id"] != id
        || old["record_count"] != count
        || old["captured_size"] != size
        || old["head_sha256"] != head
        || old["boundary_sha256"] != tail
        || proof["captured_size"] != p.guards.offset
        || proof["head_sha256"] != p.guards.head
        || proof["boundary_sha256"] != p.guards.tail
        || proof["history_boundary_digest"].as_str() != state.history_boundary_digest.as_deref()
        || !["origin_fingerprint", "header_fingerprint"]
            .iter()
            .all(|k| {
                proof[k]
                    .as_str()
                    .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            })
    {
        return Ok(false);
    }
    match checkpoint::verify(db, key, p, true) {
        Ok(()) => Ok(true),
        Err(e) if e.is::<rusqlite::Error>() => Err(e),
        Err(_) => Ok(false),
    }
}
