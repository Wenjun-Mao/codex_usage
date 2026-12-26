//! Incremental, source-guarded language accounting for schema-7 ledgers.
mod archive;
mod audio;
mod checkpoint;
mod counters;
mod events;
mod handoff;
mod history;
mod invalidate;
mod inventory;
mod parser;
mod plan;
mod project;
mod proof;
mod reader;
mod rebind;
mod recovery;
mod retained;
mod schedule;
mod stage;
pub use archive::ArchiveRecovery;
pub use audio::{audio_pending, resume_audio};
pub use inventory::SourceChanged;
pub use schedule::CaptureLimits;
mod state;
mod store;
mod transitions;

use crate::{events::Dimensions, history::History, inventory::Inventory, store::Store};
use anyhow::Result;
use chrono::Utc;
use rusqlite::{Connection, TransactionBehavior};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;

#[derive(Default, Serialize)]
struct CacheStats {
    baseline_pending: bool,
    staged_files: usize,
    rebuilt_files: usize,
    deferred_files: usize,
    resumable_files: usize,
    history_bytes: u64,
    parse_bytes: u64,
    files_total: usize,
    files_current: usize,
    files_archived: usize,
    files_parsed: usize,
    files_full_parsed: usize,
    files_appended: usize,
    append_fallbacks: usize,
    source_bytes_read: u64,
    pending_files: i64,
    pending_bytes: i64,
    files_reused: usize,
    files_removed: usize,
    files_missing_retained: usize,
    storage_metadata_reads: usize,
    storage_files_reused: usize,
    storage_files_missing_marked: usize,
    file_errors: usize,
    rebuilt: bool,
    legacy_cleanup_errors: usize,
    cache_errors: usize,
    worker_infrastructure_errors: usize,
    worker_serial_fallbacks: usize,
    direct_fallback: bool,
}

/// Publish one inventory snapshot. The caller admits the writer and owns
/// capture-run, quota and historical recovery. Inline image changes are atomic.
pub fn capture(db: &mut Connection, home: &Path, auto_transitions: bool) -> Result<Value> {
    capture_with_limits(db, home, auto_transitions, CaptureLimits::default(), &[])
}

/// One batch, including staged repairs. Only a true `baseline_pending` in
/// the committed result requests an automatic continuation. Pending byte
/// counts alone include blocked and unterminated rows.
pub fn capture_with_limits(
    db: &mut Connection,
    home: &Path,
    auto_transitions: bool,
    limits: CaptureLimits,
    preferred_paths: &[String],
) -> Result<Value> {
    capture_scoped(db, home, home, auto_transitions, limits, preferred_paths)
}

/// The runtime, not rollout metadata, admits the project discovery root.
/// Library users default to the home itself. A CLI profile may also own
/// siblings of that home under its verified private fixture.
pub fn capture_scoped(
    db: &mut Connection,
    home: &Path,
    project_root: &Path,
    auto_transitions: bool,
    limits: CaptureLimits,
    preferred_paths: &[String],
) -> Result<Value> {
    // The library caller may supply a home alias, but never follow an alias
    // below that boundary. Keep the original spelling in inventory receipts.
    let root = std::path::absolute(project_root)?;
    let canonical = dunce::canonicalize(&root)?;
    let project_root = if home == project_root && root.symlink_metadata()?.is_symlink() {
        canonical.clone()
    } else {
        anyhow::ensure!(
            project::checked(&root, &std::path::absolute(home)?).is_some(),
            "unowned project discovery root"
        );
        root
    };
    anyhow::ensure!(
        project_root.parent().is_some() && canonical.parent().is_some(),
        "unowned project discovery root"
    );
    anyhow::ensure!(
        limits.file_bytes > 0 && limits.batch_bytes > 0,
        "empty capture budget"
    );
    let mut remaining = limits.batch_bytes;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let inv = Inventory::load(home, &project_root)?;
    let mut history = History::new(&inv);
    history.full_quantum = limits.file_bytes.min(limits.batch_bytes);
    let store = Store {
        db: &tx,
        now: state::iso(Utc::now()),
    };
    let mut old = checkpoint::load(&tx)?;
    let mut changed = retained::reconcile(&store, &old, &mut history)?;
    if changed {
        old = checkpoint::load(&tx)?;
    }
    let fresh = old.is_empty()
        && !tx.query_row("select exists(select 1 from ledger_generations)", [], |r| {
            r.get::<_, bool>(0)
        })?;
    let scheduler = schedule::Schedule::load(&tx)?;
    handoff::import_replicas(&tx, &mut old, &mut history)?;
    let groups = plan::groups(&tx, &old, &mut history, &scheduler, preferred_paths)?;
    let mut stats = CacheStats {
        files_total: groups.len(),
        files_current: groups.len(),
        ..Default::default()
    };
    let mut jobs = Vec::new();
    let mut installed = Vec::new();
    let mut invalidated = std::collections::HashSet::new();
    let mut yielded = false;
    for key in scheduler.order(&groups, &old, preferred_paths) {
        let g = &groups[key];
        let s = &inv.files[g.files[0]];
        stats.files_archived += usize::from(s.storage == "archived");
        let prior = old.get(key);
        if let Some(p) = prior.filter(|p| p.bound && p.legacy) {
            tx.prepare_cached(
                "insert into schema_meta values(?,?) on conflict(key) do update
                set value=excluded.value where value!=excluded.value",
            )?
            .execute((format!("native-upgrade:{key}"), &p.digest))?;
        }
        if history.held.contains(key) {
            stats.file_errors += 1;
            continue;
        }
        if invalidated.contains(key) {
            stats.deferred_files += 1;
            continue;
        }
        let blocked = prior.and_then(|p| p.state.as_ref()).is_some_and(|state| {
            state
                .history_dependencies
                .iter()
                .any(|b| history.blocked.contains(&b.thread_id.to_ascii_lowercase()))
        });
        if g.warm && !blocked {
            stats.files_reused += 1;
            continue;
        }
        if g.issue.as_deref() == Some(schedule::DEFER)
            || (remaining == 0 && !g.partial_header && g.issue.is_none() && !blocked)
        {
            stats.deferred_files += 1;
            if prior.is_none_or(|p| p.generation.is_none() && !p.protected) {
                changed |= store.error(key, s, prior, "")?;
            }
            continue;
        }
        stats.files_parsed += 1;
        if g.partial_header && g.issue.is_none() {
            yielded |= scheduler.untried(key);
            scheduler.attempted(&tx, key)?;
            changed |= store.error(key, s, prior, "")?;
            continue;
        }
        history.quantum = limits.file_bytes.min(remaining);
        let before = history.primary;
        let work = if let Some(reason) = &g.issue {
            Err(anyhow::anyhow!(reason.clone()))
        } else if blocked {
            Err(anyhow::anyhow!(checkpoint::DEPENDENCY))
        } else {
            plan::prepare(&tx, key, g, prior, &mut history)
        };
        remaining -= history.primary - before;
        match work {
            Ok(None) => {
                scheduler.attempted(&tx, key)?;
                stats.staged_files += 1;
                stats.resumable_files += 1;
                changed |= store.error(key, s, prior, stage::PROGRESS)?;
            }
            Ok(Some(work)) => {
                if work.parsed.conflict {
                    stats.file_errors += 1;
                    scheduler.attempted(&tx, key)?;
                } else if work.parsed.more {
                    scheduler.attempted(&tx, key)?;
                    stats.resumable_files += 1;
                } else {
                    scheduler.clear(&tx, key)?;
                }
                if work.append {
                    stats.files_appended += 1
                } else {
                    stats.files_full_parsed += 1
                }
                let target = if let Some(install) = &work.stage {
                    install.retire(&store, key, prior.unwrap(), &work.parsed)?;
                    stats.rebuilt_files += 1;
                    install.target.clone()
                } else {
                    key.clone()
                };
                let replace = work.replace && prior.is_some_and(|p| p.generation.is_some());
                let job = store.publish(&target, s, g, prior, work)?;
                if g.stage {
                    installed.push((
                        target.clone(),
                        job.generation,
                        prior.unwrap().generation.unwrap(),
                    ));
                }
                jobs.push(job);
                if replace {
                    invalidated.extend(invalidate::descendants(
                        &tx,
                        &[&prior.unwrap().path, s.name()],
                        &target,
                    )?);
                }
                changed = true;
            }
            Err(e) if e.is::<rusqlite::Error>() => return Err(e),
            Err(e) if e.to_string() == schedule::DEFER => {
                stats.deferred_files += 1;
                if prior.is_none() {
                    changed |= store.error(key, s, prior, "")?;
                }
            }
            Err(e) => {
                yielded |= scheduler.untried(key);
                if e.to_string() == checkpoint::STALE
                    && !g.stage
                    && prior.is_some_and(|p| {
                        p.valid
                            && p.path == s.name()
                            && p.error.is_empty()
                            && !p.protected
                            && p.guards.offset <= s.stamp.size
                    })
                {
                    stats.baseline_pending = true;
                }
                scheduler.attempted(&tx, key)?;
                stats.file_errors += 1;
                if prior.is_some_and(|p| p.generation.is_some()) {
                    stats.append_fallbacks += 1
                }
                changed |= store.error(key, s, prior, &plan::reason(&e))?;
            }
        }
    }
    let assigned: std::collections::HashSet<_> = inv.files.iter().map(|s| s.name()).collect();
    for (key, p) in &old {
        if groups.contains_key(key) {
            continue;
        }
        if !p.protected && p.generation.is_none() && assigned.contains(p.path.as_str()) {
            // A pending inventory placeholder has no facts or parser authority.
            let disposable:bool = tx.query_row(
                "select not exists(select 1 from usage_records where file_key=?1)
                 and not exists(select 1 from ledger_generations join ledger_sources using(source_id) where
                 source_key=?1)
                 and not exists(select 1 from parser_checkpoints where file_key=?1)",[key],|r|r.get(0))?;
            if disposable {
                tx.execute("delete from files where file_key=?", [key])?;
                tx.execute("delete from ledger_sources where source_key=?", [key])?;
                changed = true;
                continue;
            }
        }
        stats.files_missing_retained += 1;
        if !p.missing {
            store.missing(key)?;
            changed = true;
            stats.files_removed += 1;
        }
    }
    let mut dimensions = Dimensions::default();
    let mut audio_rotations = std::collections::BTreeMap::new();
    jobs.sort_by(|a, b| a.key.cmp(&b.key));
    for job in jobs {
        if let Some(prev) = job.audio.prefix {
            audio_rotations.insert(prev, job.generation);
        }
        dimensions.materialize(&tx, job)?;
    }
    stage::verify_installs(&tx, &installed)?;
    if fresh && changed {
        tx.execute(
            "insert or ignore into ledger_meta values('normalized_ownership_version','3')",
            [],
        )?;
    }
    if auto_transitions {
        changed |= transitions::refresh(&tx, home, &project_root)?;
    }
    (stats.pending_files, stats.pending_bytes) = tx.query_row(
        "select count(*), coalesce(sum(f.size_bytes-coalesce(p.byte_offset,0)),0)
         from files f left join parser_checkpoints p using(file_key) where not f.is_missing and
         f.size_bytes>coalesce(p.byte_offset,0)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    changed |= audio::recover(
        &tx,
        &old,
        &groups,
        &mut history,
        remaining,
        &audio_rotations,
    )?;
    stats.source_bytes_read = history.bytes;
    stats.baseline_pending |= invalidated
        .iter()
        .any(|key| groups.contains_key(key) && !history.held.contains(key));
    stats.baseline_pending |= stats.resumable_files > 0
        || (stats.deferred_files > 0
            && (yielded
                || stats.files_appended + stats.files_full_parsed > 0
                || history.headers > 0));
    stats.parse_bytes = history.primary;
    stats.history_bytes = history.extra;
    if changed {
        usage_ledger::advance(&tx)?;
    }
    for i in history.pins {
        inv.files[i].stable()?;
    }
    tx.commit()?;
    Ok(serde_json::to_value(stats)?)
}
