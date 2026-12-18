use crate::{
    checkpoint::{self, Catalog, INVALID},
    history::History,
    inventory::Physical,
    proof::{self, Proof},
    recovery,
    store::Store,
};
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

const PREFIX: &str = "retained-accounting:";
const ERROR: &str = "PaginatedHistoryError: paginated_accounting_incomparable_captures";

/// Election is deliberately independent of raw availability. A longer,
/// missing capture may be our only evidence of a genuine suffix.
pub fn reconcile(store: &Store, old: &Catalog, h: &mut History<'_>) -> Result<bool> {
    let db = store.db;
    let mut families = BTreeMap::<String, BTreeSet<String>>::new();
    let owners = checkpoint::physical_owners(db)?;
    for (key, p) in old {
        if (p.protected || p.generation.is_some())
            && let Some(id) = Physical::parse(Path::new(&p.path))
        {
            families.entry(id.physical).or_default().insert(key.clone());
        }
    }
    let mut prior = BTreeMap::new();
    let mut q =
        db.prepare("select key,value from schema_meta where key glob 'retained-accounting:*'")?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let value: Value = serde_json::from_str(&r.get::<_, String>(1)?)?;
        let id = value["physical_id"].as_str().context(INVALID)?.to_string();
        ensure!(
            r.get::<_, String>(0)?
                == format!(
                    "{PREFIX}{}",
                    value["physical_key"].as_str().context(INVALID)?
                ),
            INVALID
        );
        let keys = families.entry(id.clone()).or_default();
        for item in value["members"].as_array().context(INVALID)? {
            keys.insert(item["key"].as_str().context(INVALID)?.to_string());
        }
        ensure!(prior.insert(id, value).is_none(), INVALID);
    }
    let mut changed = false;
    for (id, keys) in families {
        let previous = prior.get(&id);
        let declared = format!("codex-usage:page:{id}");
        if previous.is_none() && keys.len() == 1 {
            let key = keys.first().unwrap();
            let p = &old[key];
            if p.generation.is_none() && p.protected && p.receipt.is_none()
                && owners.get(&id).is_some_and(|o|o.0==*key)
                && !db.prepare("select 1 from ledger_generations join ledger_sources using(source_id) where source_key=?")?.exists([key])? {
                match proof::load(db,key,key,p){
                    Ok(proof) if proof.generation.is_none()=>{
                        recovery::normalize(store,key,p)?;
                        changed=true;
                    }
                    Err(e) if e.is::<rusqlite::Error>()=>return Err(e),
                    _=>{}
                }
            }
        }
        if previous.is_none()
            && (keys.len() < 2
                || !(owners.contains_key(&id)
                    || keys.contains(&declared)
                    || keys.iter().any(|k| {
                        old[k]
                            .state
                            .as_ref()
                            .is_some_and(|s| s.root().history_mode == "paginated")
                    })))
        {
            continue;
        }
        let canonical = previous
            .and_then(|v| v["physical_key"].as_str())
            .map(str::to_owned)
            .or_else(|| owners.get(&id).map(|o| o.0.clone()))
            .or_else(|| {
                keys.iter().find_map(|k| {
                    let p = old.get(k)?;
                    let physical = Physical::parse(Path::new(&p.path))?;
                    let root = p.state.as_ref()?.root();
                    (root.history_mode == "paginated")
                        .then(|| root.identity(Some(&physical)).ok())
                        .flatten()
                        .map(|v| v.0)
                })
            })
            .unwrap_or(declared);
        let mut proofs = BTreeMap::new();
        for k in &keys {
            let Some(p) = old.get(k) else { continue };
            if Physical::parse(Path::new(&p.path)).is_none_or(|s| s.physical != id) {
                continue;
            }
            if p.generation.is_none() && db.prepare_cached("select 1 from ledger_generations join ledger_sources using(source_id) where source_key=?")?.exists([k])? &&
                !previous.is_some_and(|v|v["version"]==1 && v["projection"]==1 &&
                    v["members"].as_array().is_some_and(|m|m.iter().any(|item|item["key"]==*k && item["normalized"]["id"].is_i64()))) {
                continue
            }
            match proof::load(db, k, &canonical, p) {
                Ok(proof) => {
                    proofs.insert(k.clone(), proof);
                }
                Err(e) if e.is::<rusqlite::Error>() => return Err(e),
                Err(_) => {}
            }
        }
        let winner = proofs
            .iter()
            .find(|(_, p)| {
                proofs.len() == keys.len() && proofs.values().all(|other| p.covers(other))
            })
            .map(|(k, _)| k.clone());
        let unresolved = winner.is_none();
        let selected = winner.or_else(|| {
            let prior = previous?;
            let k = prior["selected"].as_str()?;
            let proof = proofs.get(k)?;
            (prior["version"] == 1
                && prior["projection"] == 1
                && prior["facts"][k] == proof.facts
                && prior["bindings"].as_array()?.contains(&proof.binding))
            .then(|| k.to_owned())
        });
        if let Some(k) = &selected {
            if !unresolved && recovery::adopt(store, h, old, &keys, k, &canonical, &id)? {
                db.execute(
                    "delete from schema_meta where key=?",
                    [format!("{PREFIX}{canonical}")],
                )?;
                changed = true;
                continue;
            }
            if !unresolved && let Some(raw) = h.inventory.by_id.get(&id) {
                // A selected missing donor covers the money, not the live
                // parser. Keep the canonical source visibly incomplete.
                let short = raw
                    .iter()
                    .all(|&i| h.inventory.files[i].stamp.size < proofs[k].offset);
                let reason = if short {
                    crate::plan::SHORT
                } else {
                    crate::plan::REPLICA
                };
                let message = format!("stale append checkpoint: PaginatedHistoryError: {reason}");
                changed |= db.execute(
                    "update files set error=?1 where file_key=?2 and error!=?1",
                    (&message, &canonical),
                )? > 0;
                changed |= db.execute(
                    "update ledger_sources set is_stale=1,error=?1,stale_reason=?1
                    where source_key=?2 and (is_stale!=1 or error!=?1 or stale_reason!=?1)",
                    (&message, &canonical),
                )? > 0;
            }
            if proofs[k].generation.is_none() {
                recovery::normalize(store, k, &old[k])?;
                proofs.insert(k.clone(), proof::load(db, k, &canonical, &old[k])?);
                changed = true;
            }
        }
        let receipt = receipt(
            &id,
            &canonical,
            &keys,
            &proofs,
            selected.as_deref(),
            unresolved,
            previous,
        );
        if previous != Some(&receipt) {
            db.execute(
                "insert or replace into schema_meta values(?,?)",
                (format!("{PREFIX}{canonical}"), receipt),
            )?;
            changed = true;
        }
        for key in &keys {
            let status = if selected.as_ref() == Some(key) {
                "trusted"
            } else if unresolved {
                "staging"
            } else {
                "superseded"
            };
            changed |= set_status(db, key, status, unresolved)?;
        }
        h.held.extend(keys);
        // Accounting-only receipts cannot supply a baseline. If *all* raw
        // predecessors are absent, a new page can still maintain a verified
        // on-page high-water mark without borrowing any retained counter.
        if h.inventory.has(&id) {
            h.blocked.insert(id);
        }
    }
    Ok(changed)
}

fn receipt(
    id: &str,
    canonical: &str,
    keys: &BTreeSet<String>,
    proofs: &BTreeMap<String, Proof>,
    selected: Option<&str>,
    unresolved: bool,
    previous: Option<&Value>,
) -> Value {
    let mut facts = json!({});
    let mut bindings = Vec::new();
    let mut members = Vec::new();
    for k in keys {
        if let Some(p) = proofs.get(k) {
            members.push(p.binding.clone());
            if !unresolved || selected == Some(k) {
                bindings.push(p.binding.clone());
                facts[k] = p.facts.clone();
            }
        } else {
            members.push(json!({"key":k,"unavailable":true}));
        }
    }
    let mut receipt = json!({"version":1,"projection":1,"physical_id":id,"physical_key":canonical,
        "members":members,"bindings":bindings,"selected":selected,"facts":facts,
        "status":if selected.is_some(){"selected"}else{"quarantined"},
        "reason":if unresolved{"incomparable_captures"}else{"stored_fact_prefix"}});
    if unresolved
        && selected.is_some()
        && let Some(prior) = previous
    {
        receipt["unresolved"] = json!(true);
        receipt["last_complete_proof"]=prior.get("last_complete_proof").cloned().unwrap_or_else(||
            json!({"selected":prior["selected"],"members":prior["members"],"facts":prior["facts"]}));
    }
    receipt
}

fn set_status(db: &Connection, key: &str, status: &str, unresolved: bool) -> Result<bool> {
    let mut changed = false;
    if status != "trusted" {
        changed = db.execute(
            "update ledger_generations set status=?1 where status='trusted'
            and source_id=(select source_id from ledger_sources where source_key=?2)",
            (status, key),
        )? > 0;
    }
    changed|=db.execute("update ledger_generations set status=?1
        where source_id=(select source_id from ledger_sources where source_key=?2)
        and status!=?1 and generation_id=(select generation_id from ledger_generations join ledger_sources using(source_id)
           where source_key=?2 order by generation_number desc limit 1)",(status,key))?>0;
    if changed {
        db.execute("insert or ignore into dirty_transition_tasks select distinct session_id from usage_records where file_key=?",[key])?;
    }
    if unresolved {
        changed |= db.execute(
            "update ledger_sources set error=?1,is_stale=1,stale_reason=?1 where source_key=?2
            and (is_stale!=1 or error!=?1 or stale_reason!=?1)",
            (ERROR, key),
        )? > 0;
    } else {
        changed|=db.execute("update ledger_sources set error='',is_stale=0,stale_reason='' where source_key=? and error=?",(key,ERROR))?>0;
    }
    Ok(changed)
}
