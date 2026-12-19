use crate::{
    counters::Usage,
    history::{Baseline, History},
    inventory::{Guards, Input, Inventory},
    parser::{Parsed, Record, parse},
    project::Project,
    reader::MAX_ROW,
    state::State,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::time::Instant;

const MAX_PROJECTION: usize = 64 << 20;

pub(crate) struct Projection<'a> {
    pub input: &'a mut Input,
    pub timing: &'a mut usage_signals::ArchiveTiming,
    last_counter: &'a mut Option<u64>,
    bytes: &'a mut usize,
}

impl Projection<'_> {
    fn charge(&mut self, amount: usize) -> Result<()> {
        *self.bytes = self.bytes.saturating_add(amount);
        ensure!(*self.bytes <= MAX_PROJECTION, "archive projection limit");
        Ok(())
    }

    // One long turn context can be cloned by thousands of tiny usage rows.
    // Bound those copies before allocating, not after serializing a slice.
    pub fn reserve_record(&mut self, state: &State, project: &Project) -> Result<()> {
        let m = &state.metadata;
        let fixed = size_of::<Record>()
            + m.session_id.len()
            + m.parent_thread_id.len()
            + state.current_turn_id.len()
            + state.current_model.len()
            + state.current_mode.len()
            + state.current_effort.len()
            + "subagent".len()
            + project.key.len()
            + project.label.len()
            + project.cwd.len()
            + project.repository.len()
            + project.branch.len();
        let aliases = project
            .aliases
            .iter()
            .map(|v| v.len() + size_of::<String>())
            .sum::<usize>();
        self.charge(fixed + aliases)
    }
}

pub(crate) fn verify_counter(
    projection: &mut Projection<'_>,
    state: &State,
    row: &Value,
    timed: bool,
) -> Result<()> {
    let info = &row["payload"]["info"];
    let raw = &info["total_token_usage"];
    let last = &info["last_token_usage"];
    if raw.is_null() {
        ensure!(last.is_null(), "missing archive counter");
        return Ok(());
    }
    let opening = state
        .root()
        .history_ordinal
        .context("missing archive ordinal")?;
    let ordinal = row["ordinal"].as_u64().context("missing counter ordinal")?;
    ensure!(
        timed && ordinal > projection.last_counter.unwrap_or(opening),
        "archive counter order"
    );
    *projection.last_counter = Some(ordinal);
    let before = state.previous_usage.context("missing archive baseline")?;
    let now = Usage::verified(raw).context("invalid archive counter")?;
    if now == before {
        return Ok(());
    }
    let response = Usage::verified(last).context("missing response counter")?;
    ensure!(
        response.total_tokens > 0
            && now.covers(before)
            && now
                .array()
                .into_iter()
                .zip(before.array())
                .map(|(n, p)| n - p)
                .eq(response.array()),
        "unverified archive delta"
    );
    Ok(())
}

pub(super) struct Replay {
    pub inventory: Inventory,
    pub opening: Baseline,
    pub timing: usage_signals::ArchiveTiming,
    pinned: Option<(Input, Guards)>,
    last_counter: Option<u64>,
    pub(super) partial: Option<Parsed>,
    bytes: usize,
}

impl Replay {
    pub fn new(leaf: crate::inventory::Source, opening: Baseline) -> Result<Self> {
        let timing = usage_signals::ArchiveTiming::new(
            leaf.dir.parent().context("archive home")?,
            leaf.stem(),
            &opening.digest,
            serde_json::to_value(opening.dependencies.first().context("archive reference")?)?,
            serde_json::to_value(opening.counter()?)?,
            &leaf.id.as_ref().context("archive identity")?.logical,
            leaf.stamp.size,
        )?;
        let mut inventory = Inventory::default();
        inventory
            .by_id
            .insert(leaf.id.as_ref().unwrap().physical.clone(), vec![0]);
        inventory.files.push(leaf);
        Ok(Self {
            inventory,
            opening,
            timing,
            pinned: None,
            last_counter: None,
            partial: None,
            bytes: 0,
        })
    }

    // Discard raw bytes after every parse. A restart or changed file drops
    // the in-memory projections, never the last committed generation.
    pub fn advance(&mut self, started: Instant) -> Result<Option<Parsed>> {
        let source = &self.inventory.files[0];
        // A live continuation can grow during a multi-gigabyte scan. Read
        // only its pinned extent, then require the same original windows and
        // a separate verified extension before the writer can publish it.
        if self.pinned.is_none() {
            let mut input = source.open()?;
            let extent = source.stamp.size;
            let guards = input.windows(extent, &mut 0)?.guards(extent);
            source.check(&input)?;
            self.pinned = Some((input, guards));
        }
        let mut history = History::new(&self.inventory);
        history.archive = Some(&self.opening);
        history.projection = Some(Projection {
            input: &mut self.pinned.as_mut().unwrap().0,
            timing: &mut self.timing,
            last_counter: &mut self.last_counter,
            bytes: &mut self.bytes,
        });
        history.quantum = MAX_ROW;
        history.full_quantum = MAX_ROW;
        for _ in 0..8 {
            let (start, state) = self
                .partial
                .as_ref()
                .map(|p| (p.guards.offset, p.state.clone()))
                .unwrap_or_else(|| (0, State::initial(source)));
            let next = parse(source, &mut history, state, start, false, false)?;
            ensure!(
                !next.conflict && next.guards.offset > start,
                "archive parser stalled"
            );
            history.projection.as_mut().unwrap().charge(
                next.quota.projected_bytes()
                    + serde_json::to_vec(&(&next.candidates, &next.images))?.len(),
            )?;
            if let Some(p) = self.partial.as_mut() {
                p.records.extend(next.records);
                p.candidates.extend(next.candidates);
                p.images.extend(next.images);
                p.quota.extend(next.quota);
                p.guards = next.guards;
                p.state = next.state;
                p.more = next.more;
            } else {
                self.partial = Some(next);
            }
            if !self.partial.as_ref().unwrap().more {
                let parsed = self.partial.take().unwrap();
                ensure!(
                    parsed.guards == self.pinned.take().unwrap().1
                        && parsed.state.history_gap_ordinal.is_none()
                        && !parsed.state.history_baseline_pending
                        && parsed.state.row_drain == json!({}),
                    "incomplete archive replay"
                );
                return Ok(Some(parsed));
            }
            if started.elapsed() >= super::QUANTUM {
                break;
            }
        }
        Ok(None)
    }
}
