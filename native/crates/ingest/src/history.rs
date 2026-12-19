use crate::{
    counters::Usage,
    inventory::{Inventory, Source, WINDOW, read_at, sha, uuid},
    state::{Boundary, State},
};
use anyhow::{Result, bail, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

const BUDGET: u64 = 2 * 1024 * 1024;
pub(crate) const TAIL: u64 = 256 * 1024;
const UNAVAILABLE: &str = "paginated_history_source_unavailable";
const CHANGED: &str = "paginated_history_source_changed";

#[derive(Clone, Debug, PartialEq)]
enum Counter {
    Absent,
    Barrier,
    Known(Usage),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Baseline {
    value: Counter,
    pub(crate) digest: String,
    pub(crate) dependencies: Vec<Boundary>,
}

impl Baseline {
    pub fn inherit(&mut self, ancestor: Self) {
        if self.value == Counter::Absent {
            self.value = ancestor.value;
        }
        self.digest = sha(std::mem::take(&mut self.digest) + &ancestor.digest);
        self.dependencies.extend(ancestor.dependencies);
    }

    pub fn counter(&self) -> Result<Usage> {
        match self.value {
            Counter::Known(c) => Ok(c),
            Counter::Barrier => bail!("paginated_history_replay_boundary_unresolved"),
            Counter::Absent => bail!("paginated_history_counter_unavailable"),
        }
    }
}

pub struct History<'a> {
    pub archive: Option<&'a Baseline>,
    pub projection: Option<crate::archive::Projection<'a>>,
    pub quantum: u64,
    pub extra: u64,
    pub primary: u64,
    pub full_quantum: u64,
    pub headers: usize,
    pub inventory: &'a Inventory,
    pub bytes: u64,
    pub pins: HashSet<usize>,
    pub blocked: HashSet<String>,
    pub held: HashSet<String>,
}
impl<'a> History<'a> {
    pub fn new(inventory: &'a Inventory) -> Self {
        Self {
            archive: None,
            projection: None,
            quantum: 0,
            extra: 0,
            primary: 0,
            full_quantum: 0,
            headers: 0,
            inventory,
            bytes: 0,
            pins: HashSet::new(),
            blocked: HashSet::new(),
            held: HashSet::new(),
        }
    }
    pub fn seed(&mut self, state: &mut State, source: &Source, allow_gap: bool) -> Result<()> {
        let Some(reference) = state.metadata.history_base.as_ref() else {
            return Ok(());
        };
        let id = source
            .id
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!(UNAVAILABLE))?;
        let physical = reference.thread_id.to_ascii_lowercase();
        if allow_gap
            && id.logical != id.physical
            && uuid(&physical)
            && physical != id.physical
            && reference.end_byte_offset > 0
            && !self.inventory.has(&physical)
        {
            state.history_gap_ordinal = Some(reference.end_ordinal_exclusive);
            state.history_boundary_digest = None;
            state.history_dependencies.push(reference.clone());
            state.previous_usage = None;
            return Ok(());
        }
        if let Some(opening) = self.archive {
            ensure!(opening.dependencies.first() == Some(reference), CHANGED);
            state.history_opening_usage = Some(opening.counter()?);
            return Self::apply(state, opening.clone());
        }
        let mut seen = HashSet::from([id.physical.clone()]);
        let before = self.bytes;
        let available = crate::schedule::EXTRA - self.extra;
        let seed = self.resolve(
            reference,
            &mut seen,
            &mut HashMap::new(),
            before + BUDGET.min(available),
        );
        self.extra += self.bytes - before;
        let seed = match seed {
            Err(e)
                if e.to_string() == "paginated_history_read_budget_exhausted"
                    && available < BUDGET =>
            {
                bail!(crate::schedule::DEFER)
            }
            other => other?,
        };
        Self::apply(state, seed)
    }
    fn apply(state: &mut State, seed: Baseline) -> Result<()> {
        state.previous_usage = Some(seed.counter()?);
        state.history_boundary_digest = Some(seed.digest);
        state.history_dependencies = seed.dependencies;
        state.history_baseline_pending = true;
        Ok(())
    }
    fn resolve(
        &mut self,
        reference: &Boundary,
        seen: &mut HashSet<String>,
        cache: &mut HashMap<Boundary, Baseline>,
        limit: u64,
    ) -> Result<Baseline> {
        let physical = reference.thread_id.to_ascii_lowercase();
        ensure!(seen.len() < 32, "paginated_history_chain_limit");
        ensure!(!seen.contains(&physical), "paginated_history_cycle");
        ensure!(
            !self.blocked.contains(&physical),
            "paginated_history_conflicting_baselines"
        );
        if let Some(found) = cache.get(reference) {
            return Ok(found.clone());
        }
        seen.insert(physical.clone());
        let mut result = None;
        let candidates = self
            .inventory
            .by_id
            .get(&physical)
            .ok_or_else(|| anyhow::anyhow!(UNAVAILABLE))?;
        for &index in candidates {
            let source = &self.inventory.files[index];
            if source.stamp.size < reference.end_byte_offset {
                continue;
            }
            self.pins.insert(index);
            let (mut local, parent) = read_prefix(source, reference, &mut self.bytes, limit)?;
            if let Some(parent) = parent {
                let ancestor = self.resolve(&parent, seen, cache, limit)?;
                local.inherit(ancestor);
            }
            ensure!(
                result.as_ref().is_none_or(|prior| prior == &local),
                "paginated_history_conflicting_baselines"
            );
            result = Some(local);
        }
        seen.remove(&physical);
        let result = result.ok_or_else(|| anyhow::anyhow!(UNAVAILABLE))?;
        cache.insert(reference.clone(), result.clone());
        Ok(result)
    }
}

pub(crate) fn read_prefix(
    s: &Source,
    r: &Boundary,
    bytes: &mut u64,
    limit: u64,
) -> Result<(Baseline, Option<Boundary>)> {
    let mut f = s.open().map_err(|_| anyhow::anyhow!(CHANGED))?;
    let offset = r.end_byte_offset;
    let width = TAIL.min(offset);
    let prefix_len = WINDOW.min(s.stamp.size);
    ensure!(
        *bytes + width + prefix_len <= limit,
        "paginated_history_read_budget_exhausted"
    );
    let prefix = read_at(&mut f, 0, prefix_len, bytes)?;
    let tail = read_at(&mut f, offset - width, width, bytes)?;
    s.check(&f).map_err(|_| anyhow::anyhow!(CHANGED))?;
    verify_prefix(s, r, &prefix, &tail)
}

pub(crate) fn verify_prefix(
    s: &Source,
    r: &Boundary,
    prefix: &[u8],
    tail: &[u8],
) -> Result<(Baseline, Option<Boundary>)> {
    let offset = r.end_byte_offset;
    let start = offset
        .checked_sub(tail.len() as u64)
        .ok_or_else(|| anyhow::anyhow!(UNAVAILABLE))?;
    let head = prefix
        .split_inclusive(|c| *c == b'\n')
        .next()
        .unwrap_or_default();
    let header = serde_json::from_slice::<Value>(head).unwrap_or_default();
    let p = &header["payload"];
    ensure!(
        head.ends_with(b"\n")
            && header["type"] == "session_meta"
            && p["history_mode"] == "paginated"
            && p["id"]
                .as_str()
                .is_some_and(|v| v.eq_ignore_ascii_case(&s.id.as_ref().unwrap().logical)),
        "paginated_history_header_mismatch"
    );
    let parent = Boundary::parse(&p["history_base"])?;
    let first = parent.as_ref().map_or(0, |p| p.end_ordinal_exclusive);
    let end = r.end_ordinal_exclusive;
    ensure!(
        header["ordinal"].as_u64() == Some(first) && end >= first,
        "paginated_history_metadata_ordinal_mismatch"
    );
    let value = if offset == 0 {
        ensure!(end == first, "paginated_history_endpoint_ordinal_mismatch");
        Counter::Absent
    } else {
        ensure!(
            tail.ends_with(b"\n"),
            "paginated_history_invalid_byte_boundary"
        );
        let mut lines = tail.split_inclusive(|b| *b == b'\n');
        if start > 0 {
            lines.next();
        }
        let value = last_counter(lines.rev(), first, end)?;
        ensure!(
            value != Counter::Absent || start <= head.len() as u64,
            "paginated_history_counter_outside_budget"
        );
        value
    };
    let mut hasher = Sha256::new();
    hasher.update(head);
    hasher.update(tail);
    Ok((
        Baseline {
            value,
            digest: format!("{:x}", hasher.finalize()),
            dependencies: vec![r.clone()],
        },
        parent,
    ))
}

fn last_counter<'a>(
    lines: impl Iterator<Item = &'a [u8]>,
    first: u64,
    end: u64,
) -> Result<Counter> {
    let mut endpoint = false;
    for line in lines {
        let row = serde_json::from_slice::<Value>(line).unwrap_or_default();
        let ordinal = row["ordinal"].as_u64();
        if !endpoint {
            ensure!(
                ordinal == Some(end - 1),
                "paginated_history_endpoint_ordinal_mismatch"
            );
            endpoint = true;
        }
        if row["type"] == "compacted" {
            return Ok(Counter::Barrier);
        }
        let p = &row["payload"];
        let raw = &p["info"]["total_token_usage"];
        if row["type"] != "event_msg" || p["type"] != "token_count" || raw.is_null() {
            continue;
        }
        ensure!(
            ordinal.is_some_and(|o| o >= first && o < end),
            "paginated_history_counter_ordinal_mismatch"
        );
        return Usage::strict(raw)
            .map(Counter::Known)
            .ok_or_else(|| anyhow::anyhow!("paginated_history_invalid_counter"));
    }
    ensure!(endpoint, "paginated_history_endpoint_unavailable");
    Ok(Counter::Absent)
}
