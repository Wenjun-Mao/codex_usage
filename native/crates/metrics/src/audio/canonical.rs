//! Resolve replays before filtering. The two identities are independent:
//! a call can be copied across generations; a receipt can span many calls.
use anyhow::{Result, bail};
use rusqlite::Connection;
use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    rc::Rc,
};

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Kind {
    Generate,
    Extend,
    Lookup,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Outcome {
    Succeeded,
    Attempted,
    Failed,
    Unverified,
}

pub(super) struct Project {
    pub key: String,
    pub label: String,
}

#[derive(Clone)]
pub(super) struct Operation {
    pub timestamp_us: i64,
    pub project: Rc<Project>,
    pub kind: Kind,
    pub outcome: Outcome,
    pub requested_ms: Option<u64>,
    pub elapsed_ms: Option<u64>,
    pub allow_estimate: bool,
}

struct Call {
    op: Operation,
    owner: String,
    receipt: String,
    wav: Option<u64>,
    conflict: bool,
}

impl Call {
    fn merge_copy(&mut self, other: Self) {
        let a = &mut self.op;
        let b = other.op;
        if b.timestamp_us < a.timestamp_us {
            a.timestamp_us = b.timestamp_us;
            a.project = b.project;
        } else if b.timestamp_us == a.timestamp_us && b.project.key != a.project.key {
            // Fleet can replace either key with a digest, or restore a shared
            // key. With no earlier origin, neither ordering proves ownership.
            // Keep one clip in an opaque, filterable Unassigned group.
            a.project = Rc::new(Project {
                key: usage_view::digest(&serde_json::json!({"audio_project": null})),
                label: String::new(),
            });
        }
        if self.receipt != other.receipt {
            self.conflict = true;
            self.receipt.clear();
        }
        self.conflict |= self.owner != other.owner
            || a.kind != b.kind
            || self.wav.zip(other.wav).is_some_and(|(x, y)| x != y)
            || matches!(
                (a.outcome, b.outcome),
                (Outcome::Failed, Outcome::Succeeded) | (Outcome::Succeeded, Outcome::Failed)
            );
        self.wav = self.wav.or(other.wav);
        a.kind = a.kind.min(b.kind);
        // A terminal failure supersedes a pending copy. Success and failure
        // together remain a conflict regardless of the order of the copies.
        a.outcome = match (a.outcome, b.outcome) {
            (Outcome::Failed, _) | (_, Outcome::Failed) => Outcome::Failed,
            _ => a.outcome.min(b.outcome),
        };
        a.allow_estimate &= b.allow_estimate;
        if a.requested_ms != b.requested_ms {
            a.requested_ms = None;
        }
        if a.elapsed_ms != b.elapsed_ms {
            a.elapsed_ms = None;
        }
    }
}

// Observe vetoes before folding copies: a conflict can erase a receipt,
// and keeping the earliest copy can hide a later metered retrieval.
#[derive(Default)]
struct PricingVetoes {
    submissions: HashSet<String>,
    lookups: HashMap<String, HashMap<String, i64>>,
}

impl PricingVetoes {
    fn observe(&mut self, call: &Call) {
        if call.op.allow_estimate || call.receipt.is_empty() {
            return;
        }
        if call.op.kind != Kind::Lookup {
            self.submissions.insert(call.receipt.clone());
        } else if call.op.outcome == Outcome::Succeeded {
            let latest = self
                .lookups
                .entry(call.owner.clone())
                .or_default()
                .entry(call.receipt.clone())
                .or_default();
            *latest = (*latest).max(call.op.timestamp_us);
        }
    }

    fn applies(&self, call: &Call) -> bool {
        self.submissions.contains(&call.receipt)
            || self
                .lookups
                .get(&call.owner)
                .and_then(|by_receipt| by_receipt.get(&call.receipt))
                .is_some_and(|&at| at > call.op.timestamp_us)
    }
}

fn calls(db: &Connection) -> Result<HashMap<String, Call>> {
    // Drive the indexed joins from the sparse auxiliary facts. No language,
    // rollout or project catalog scan, nor a self-join of repeated lookups.
    let mut stmt = db.prepare_cached(
        "SELECT a.call_hash,a.owner_hash,a.receipt_hash,a.timestamp_us,a.project_id,
                a.kind,a.outcome,a.requested_ms,a.elapsed_ms,a.wav_bytes,a.allow_estimate,
                p.project_key,p.label
         FROM main.ledger_audio_events a
         CROSS JOIN main.ledger_generations g USING(generation_id)
         CROSS JOIN main.ledger_projects p USING(project_id)
         WHERE g.status='trusted'",
    )?;
    let mut rows = stmt.query([])?;
    let mut projects = HashMap::new();
    let mut calls = HashMap::<String, Call>::new();
    let mut vetoes = PricingVetoes::default();
    while let Some(r) = rows.next()? {
        let project = match projects.entry(r.get::<_, i64>(4)?) {
            Entry::Vacant(e) => e.insert(Rc::new(Project {
                key: r.get(11)?,
                label: r.get(12)?,
            })),
            Entry::Occupied(e) => e.into_mut(),
        };
        let receipt: String = r.get(2)?;
        let nonnegative = |i: usize| {
            r.get::<_, Option<i64>>(i)
                .map(|n| n.and_then(|v| u64::try_from(v).ok()))
        };
        let wav = nonnegative(9)?.filter(|n| *n > 0);
        let kind = match r.get_ref(5)?.as_str()? {
            "generate" => Kind::Generate,
            "extend" => Kind::Extend,
            "lookup" => Kind::Lookup,
            _ => bail!("invalid audio operation"),
        };
        let outcome = match r.get_ref(6)?.as_str()? {
            "succeeded" if wav.is_some() && !receipt.is_empty() => Outcome::Succeeded,
            "attempted" => Outcome::Attempted,
            "failed" => Outcome::Failed,
            "unverified" | "succeeded" => Outcome::Unverified,
            _ => bail!("invalid audio outcome"),
        };
        let call = Call {
            owner: r.get(1)?,
            receipt,
            wav: wav.filter(|_| outcome == Outcome::Succeeded),
            conflict: false,
            op: Operation {
                kind,
                outcome,
                project: Rc::clone(project),
                timestamp_us: r.get(3)?,
                requested_ms: nonnegative(7)?
                    .filter(|ms| (100..=180_000).contains(ms) && ms.is_multiple_of(100)),
                elapsed_ms: nonnegative(8)?,
                allow_estimate: r.get::<_, i64>(10)? == 1,
            },
        };
        vetoes.observe(&call);
        let key = r.get_ref(0)?.as_str()?;
        if let Some(existing) = calls.get_mut(key) {
            existing.merge_copy(call);
        } else {
            calls.insert(key.to_owned(), call);
        }
    }
    // A retrieval can rule out pricing even after a direct success, but
    // only the pending-submission path below can use it to confirm a clip.
    if !vetoes.submissions.is_empty() || !vetoes.lookups.is_empty() {
        for call in calls.values_mut() {
            if matches!(call.op.outcome, Outcome::Attempted | Outcome::Succeeded)
                && call.op.kind != Kind::Lookup
                && vetoes.applies(call)
            {
                call.op.allow_estimate = false;
            }
        }
    }
    Ok(calls)
}

struct Receipt<'a> {
    id: &'a str,
    op: Operation,
    wav: Option<u64>,
    conflict: bool,
}

impl<'a> Receipt<'a> {
    fn consider(&mut self, id: &'a str, origin: &Operation, proof: &Call) {
        let op = &mut self.op;
        self.conflict |= proof.conflict || self.wav.zip(proof.wav).is_some_and(|(x, y)| x != y);
        self.wav = self.wav.or(proof.wav);
        op.allow_estimate &= origin.allow_estimate && proof.op.allow_estimate;
        if op.kind != origin.kind || op.requested_ms != origin.requested_ms {
            op.requested_ms = None;
        }
        // Prefer confirmed origins, then actual pending submissions. Neither
        // local generation IDs nor fleet remapping determine attribution.
        if (proof.op.outcome, origin.timestamp_us, id) < (op.outcome, op.timestamp_us, self.id) {
            self.id = id;
            op.timestamp_us = origin.timestamp_us;
            op.project = Rc::clone(&origin.project);
            op.kind = origin.kind;
            op.elapsed_ms = origin.elapsed_ms;
            op.outcome = proof.op.outcome;
        }
    }
}

pub(super) fn visit(db: &Connection, mut emit: impl FnMut(&Operation) -> Result<()>) -> Result<()> {
    let calls = calls(db)?;
    let mut pending = HashMap::<_, (&str, &Operation)>::new();
    let mut receipts = HashMap::<&str, Receipt>::new();
    for (id, call) in &calls {
        let op = &call.op;
        if op.kind == Kind::Lookup {
            continue;
        }
        if call.conflict && call.receipt.is_empty() {
            emit(&Operation {
                outcome: Outcome::Unverified,
                ..op.clone()
            })?;
            continue;
        }
        if call.receipt.is_empty() {
            emit(op)?;
            continue;
        }
        if !call.conflict && op.outcome == Outcome::Attempted {
            let first = pending
                .entry((&call.owner, &call.receipt))
                .or_insert((id, op));
            if (op.timestamp_us, id.as_str()) < (first.1.timestamp_us, first.0) {
                *first = (id, op);
            }
        }
        match receipts.entry(&call.receipt) {
            Entry::Vacant(entry) => {
                entry.insert(Receipt {
                    id,
                    op: op.clone(),
                    wav: call.wav,
                    conflict: call.conflict,
                });
            }
            Entry::Occupied(mut entry) => entry.get_mut().consider(id, op, call),
        }
    }
    // A retrieval never creates activity, contributes time or supplies a
    // duration. A later direct completion can also settle a pending copy.
    for proof in calls.values() {
        if proof.conflict || proof.op.outcome != Outcome::Succeeded {
            continue;
        }
        if let Some(&(id, origin)) = pending.get(&(&proof.owner, &proof.receipt))
            && proof.op.timestamp_us > origin.timestamp_us
            && let Some(receipt) = receipts.get_mut(proof.receipt.as_str())
        {
            receipt.consider(id, origin, proof);
        }
    }
    for mut receipt in receipts.into_values() {
        if receipt.conflict {
            receipt.op.outcome = Outcome::Unverified;
        }
        emit(&receipt.op)?;
    }
    Ok(())
}
