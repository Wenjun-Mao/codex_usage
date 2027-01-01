mod retry;
use crate::{
    checkpoint::{self, Catalog, DEPENDENCY, INVALID, STALE, Saved},
    history::History,
    inventory::{Inventory, Physical, Stamp},
    parser::{Mode, Parsed, parse},
    rebind::rebind,
    schedule::{self, DEFER, EXTRA, Schedule},
    state::State,
};
use anyhow::{Context, Result, ensure};
pub use retry::reason;
use rusqlite::{Connection, OptionalExtension};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

pub const REPLICA: &str = "paginated_history_replica_prefix_conflict";
pub const SHORT: &str = "paginated_history_replica_shorter_than_retained_prefix";

#[derive(Default)]
pub struct Group {
    pub stage: bool,
    pub pruned: bool,
    pub files: Vec<usize>,
    pub members: Vec<(String, Stamp)>,
    pub issue: Option<String>,
    pub warm: bool,
    pub partial_header: bool,
}
pub struct Work {
    pub stage: Option<crate::stage::Install>,
    pub parsed: Parsed,
    pub append: bool,
    pub replace: bool,
}

pub fn groups(
    db: &Connection,
    old: &Catalog,
    h: &mut History<'_>,
    schedule: &Schedule,
    preferred: &[String],
) -> Result<BTreeMap<String, Group>> {
    let mut paths = HashMap::new();
    let mut mirrors = HashMap::new();
    let mut owners = HashMap::<String, HashSet<String>>::new();
    let mut legacy = HashMap::new();
    let retained = checkpoint::unbound_sources(db)?;
    for (key, path) in &retained {
        if let Some(id) = Physical::parse(Path::new(path)) {
            owners.entry(id.physical).or_default().insert(key.clone());
        }
    }
    let unbound_paths: HashSet<_> = retained.values().map(String::as_str).collect();
    let bindings = checkpoint::physical_owners(db)?;
    for (k, p) in old {
        if p.generation.is_some() || p.protected {
            if let Some(other) = paths.insert(p.path.as_str(), k) {
                ensure!(
                    h.held.contains(other) && h.held.contains(k),
                    "ambiguous stored source path"
                );
            }
            if let Some(id) = Physical::parse(Path::new(&p.path)) {
                if p.legacy
                    && p.bound
                    && !p.protected
                    && id.logical.eq_ignore_ascii_case(&p.session)
                {
                    legacy.insert(id.physical.clone(), k);
                }
                owners.entry(id.physical).or_default().insert(k.clone());
            }
            if let Some(receipt) = &p.receipt
                && p.valid
                && receipt.offset == p.guards.offset
            {
                for (name, stamp) in &receipt.members {
                    mirrors.insert(name.as_str(), (k, stamp));
                }
            }
        }
    }
    let mut result = BTreeMap::<String, Group>::new();
    for (i, s) in h.inventory.files.iter().enumerate() {
        let mut error = None;
        let mut partial = false;
        let key = if let Some(k) = paths.get(s.name()) {
            (*k).clone()
        } else if let Some(id) = &s.id
            && let Some(&k) = legacy.get(&id.physical)
            && id.logical.eq_ignore_ascii_case(&old[k].session)
        {
            k.clone()
        } else if let Some((k, stamp)) = mirrors.get(s.name())
            && **stamp == s.stamp
        {
            (*k).clone()
        } else {
            match schedule::header(h, i, db) {
                Ok(Some(k)) => k,
                Ok(None) => {
                    partial = true;
                    s.fallback()
                }
                Err(e) if e.is::<rusqlite::Error>() => return Err(e),
                Err(e) => {
                    error = Some(reason(&e));
                    s.fallback()
                }
            }
        };
        ensure!(
            !retained.contains_key(&key) && !unbound_paths.contains(s.name()),
            "retained generation lacks its parser owner"
        );
        if let Some(id) = &s.id {
            owners
                .entry(id.physical.clone())
                .or_default()
                .insert(key.clone());
        }
        let g = result.entry(key).or_default();
        g.partial_header |= partial;
        g.files.push(i);
        g.members.push((s.name().to_string(), s.stamp));
        if error.is_some() {
            g.issue = error
        }
    }
    let order: Vec<_> = schedule
        .order(&result, old, preferred)
        .into_iter()
        .cloned()
        .collect();
    let mut upgrades = 0;
    let mut upgrade_bytes = 0;
    for key in &order {
        let g = result.get_mut(key).unwrap();
        let prior = old.get(key);
        // Keep the proven owner on extent ties to avoid generation churn.
        g.files.sort_by_key(|&i| {
            let s = &h.inventory.files[i];
            (
                std::cmp::Reverse(s.stamp.size),
                prior.is_none_or(|p| p.path != s.name()),
                s.storage != "active",
                s.name().to_lowercase(),
            )
        });
        let s = &h.inventory.files[g.files[0]];
        if g.partial_header && (g.files.len() != 1 || prior.is_some_and(|p| p.generation.is_some()))
        {
            g.issue = Some(INVALID.into());
        }
        if g.issue.is_none()
            && g.files.iter().any(|&i| {
                h.inventory.files[i].id.as_ref().is_some_and(|id| {
                    owners[&id.physical].len() > 1
                        || bindings.get(&id.physical).is_some_and(|(owner, logical)| {
                            *logical != id.logical
                                || (owner != key
                                    && !(prior.is_some_and(|p| p.legacy)
                                        && owner == &format!("codex-usage:page:{}", id.physical))
                                    && !prior.is_some_and(|p| {
                                        p.valid
                                            && key.starts_with("codex-usage:fallback:path:")
                                            && p.state
                                                .as_ref()
                                                .is_some_and(|s| s.valid(owner, Some(id)))
                                    }))
                        })
                })
            })
        {
            g.issue = Some(REPLICA.into());
        }
        if let Some(p) = prior
            && p.generation.is_some()
        {
            // A reinstated plaintext file cannot inherit the compressed
            // file's inode. Require a complete replay with its opening proof.
            let reinstated = p
                .state
                .as_ref()
                .is_some_and(|st| st.history_opening_usage.is_some())
                && (p.missing
                    || p.inode != s.stamp.inode
                    || p.device != s.stamp.device
                    || p.error == "paginated_history_source_unavailable");
            g.pruned = g.issue.is_none()
                && g.files.len() == 1
                && s.name() == p.path
                && crate::stage::returned::eligible(db, key, p)?;
            g.stage = restoring(p, h.inventory) || p.pending || p.legacy || reinstated || g.pruned;
            // The old INVALID diagnosis warrants one fresh proof, not an
            // unlimited replay of an already disproved, unchanged prefix.
            if g.pruned
                && p.error == crate::stage::returned::CONFLICT
                && !p.missing
                && p.size == s.stamp.size
                && p.mtime == s.stamp.mtime
            {
                g.issue = Some(p.error.clone());
            }
            if (p.legacy || g.pruned) && g.issue.is_none() {
                let cost = schedule::guard_bytes(p.guards.offset)
                    + s.stamp.size.min(crate::inventory::WINDOW);
                if upgrades >= 32 || upgrade_bytes + cost > 1 << 20 || cost > EXTRA - h.extra {
                    g.issue = Some(DEFER.into());
                } else {
                    upgrades += 1;
                    upgrade_bytes += cost;
                    h.extra += cost;
                }
            }
            if !(p.valid || p.legacy && p.bound)
                || p.protected
                || !(g.pruned || retry::allowed(p, g.stage))
            {
                g.issue = Some(INVALID.into());
            } else if p
                .state
                .as_ref()
                .is_some_and(|st| st.root().history_mode == "paginated")
                && s.id.as_ref().map(|id| &id.physical)
                    != Physical::parse(Path::new(&p.path))
                        .as_ref()
                        .map(|id| &id.physical)
            {
                g.issue = Some(REPLICA.into());
            }
            g.warm = g.issue.is_none()
                && !g.stage
                && p.error.is_empty()
                && !p.missing
                && p.path == s.name()
                && p.size == s.stamp.size
                && p.mtime == s.stamp.mtime
                && p.inode == s.stamp.inode
                && p.device == s.stamp.device
                // Another schema-7 writer may have advanced past our receipt.
                && p.receipt.as_ref().filter(|m| m.offset==p.guards.offset)
                    .map_or(g.files.len() == 1 && p.guards.offset==p.size,
                        |m| !m.more && m.members == g.members);
        } else if prior.is_some_and(|p| {
            // No generation: prepare starts at byte zero and checks the
            // decoded owner. Never transfer this retry to a different file.
            p.protected && !(p.retry_thread && g.files.len() == 1 && p.path == s.name())
        }) || db
            .prepare_cached(
                "select 1 from ledger_sources s join ledger_generations g using(source_id)
                     where source_key=? and g.status!='superseded' limit 1",
            )?
            .query_row([key], |_| Ok(()))
            .optional()?
            .is_some()
        {
            g.issue = Some(INVALID.into());
        }
        if !g.warm && g.issue.is_none() {
            h.pins.extend(&g.files);
            if let Err(e) = validate_group(g, h, prior) {
                if e.is::<rusqlite::Error>() {
                    return Err(e);
                }
                if e.to_string() == STALE
                    && prior.is_some_and(|p| {
                        p.valid
                            && !p.legacy
                            && p.path == s.name()
                            && matches!(p.error.as_str(), STALE | crate::stage::PROGRESS)
                    })
                {
                    g.stage = true;
                } else {
                    g.issue = Some(reason(&e));
                }
            }
        }
        if g.issue.is_some() {
            for &i in &g.files {
                if let Some(id) = &h.inventory.files[i].id {
                    h.blocked.insert(id.physical.clone());
                }
            }
        }
    }
    Ok(result)
}

fn restoring(p: &Saved, inv: &Inventory) -> bool {
    p.state.as_ref().is_some_and(|state| {
        state.history_gap_ordinal.is_some()
            && state
                .root()
                .history_base
                .as_ref()
                .is_some_and(|b| inv.has(&b.thread_id))
    })
}

fn validate_group(g: &Group, h: &mut History<'_>, old: Option<&Saved>) -> Result<()> {
    let owner = &h.inventory.files[g.files[0]];
    let mirrors: u64 = g.files[1..]
        .iter()
        .map(|&i| 2 * schedule::guard_bytes(h.inventory.files[i].stamp.size))
        .sum();
    let cost = mirrors
        + old
            .filter(|p| !p.legacy && p.generation.is_some())
            .map_or(0, |p| schedule::guard_bytes(p.guards.offset));
    ensure!(cost <= EXTRA, schedule::TOO_LARGE);
    // Never let a fan-out of preflight proofs starve a pending resolver.
    let ceiling = if h.extra == 0 {
        EXTRA
    } else {
        EXTRA - (2 << 20)
    };
    ensure!(cost == 0 || h.extra + cost <= ceiling, DEFER);
    h.extra += cost;
    for &i in &g.files[1..] {
        let mirror = &h.inventory.files[i];
        let n = mirror.stamp.size;
        ensure!(
            owner.windows(n, &mut h.bytes)?.guards(n) == mirror.windows(n, &mut h.bytes)?.guards(n),
            REPLICA
        );
    }
    if let Some(old) = old.filter(|o| o.generation.is_some()) {
        let n = old.guards.offset;
        ensure!(n <= owner.stamp.size, SHORT);
        let w = owner.windows(n, &mut h.bytes)?;
        ensure!(w.guards(n) == old.guards, STALE);
    }
    Ok(())
}

pub fn prepare(
    db: &Connection,
    key: &str,
    g: &Group,
    prior: Option<&Saved>,
    h: &mut History<'_>,
) -> Result<Option<Work>> {
    let source = &h.inventory.files[g.files[0]];
    if g.stage {
        return crate::stage::slice(db, key, g, prior.context(INVALID)?, h);
    }
    let mut state = State::initial(source);
    let mut offset = 0;
    let mut append = false;
    let mut replace = true;
    let old = prior.filter(|p| p.generation.is_some());
    if let Some(p) = old {
        let prev = p.state.as_ref().context(INVALID)?;
        let moved = p.inode != source.stamp.inode || p.path != source.name();
        // A retry must also prove the normalized facts, even in place.
        checkpoint::verify(db, key, p, moved || !p.error.is_empty())?;
        ensure!(
            p.inode != 0 && source.stamp.inode != 0 && source.stamp.device != 0,
            STALE
        );
        if p.error == DEPENDENCY {
            let mut proof = State::initial(source);
            proof.metadata = prev.root().clone();
            h.seed(&mut proof, source, false).map_err(|e| {
                if e.to_string() == DEFER {
                    e
                } else {
                    anyhow::anyhow!(DEPENDENCY)
                }
            })?;
            ensure!(
                proof.history_boundary_digest == prev.history_boundary_digest
                    && proof.history_dependencies == prev.history_dependencies,
                DEPENDENCY
            );
        }
        state = prev.clone();
        offset = p.guards.offset;
        append = true;
        replace = p.inode != source.stamp.inode;
        if replace
            && key.starts_with("codex-usage:page:")
            && let Some(base) = &prev.root().history_base
            && !h.inventory.has(&base.thread_id)
        {
            ensure!(
                source.name() == p.path && g.files.len() == 1 && !p.pending,
                STALE
            );
            let windows = source.windows(offset, &mut h.bytes)?;
            rebind(db, key, p, source, &windows, &mut state)?;
        }
    }
    let mode = if append { Mode::Append } else { Mode::Initial };
    let parsed =
        parse(source, h, state, offset, mode).map_err(|e| retry::parse_error(e, append))?;
    ensure!(
        checkpoint::valid_owner(&parsed.state, key, source.id.as_ref()),
        INVALID
    );
    Ok(Some(Work {
        stage: None,
        parsed,
        append,
        replace,
    }))
}
