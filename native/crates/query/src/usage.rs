use crate::{Economics, Event, Selection, Totals, economics::Turns, tasks, visit};
use anyhow::{Context, Result};
use chrono::{Duration, NaiveDate, Offset, Timelike};
use rusqlite::Connection;
use rustc_hash::FxHashSet as Set;
use std::collections::BTreeMap;
use usage_account::Prices;

pub type ByName<T> = BTreeMap<String, T>;

#[derive(Default, Debug)]
pub struct Model {
    /// Zero-based ordinal in the selected, resolved source stream.
    pub first_seen: u64,
    pub total: Totals,
    pub roles: [Totals; 2],
    pub economics: Economics,
    turns: Turns,
}

#[derive(Default, Debug)]
pub struct Group {
    pub label: String,
    pub total: Totals,
    pub roles: [Totals; 2],
    pub models: ByName<Model>,
    pub economics: Economics,
    number: usize,
    turns: Turns,
}

fn obtain<'a, T: Default>(map: &'a mut ByName<T>, key: &str) -> &'a mut T {
    if !map.contains_key(key) {
        map.insert(key.to_string(), T::default());
    }
    map.get_mut(key).unwrap()
}

impl Group {
    fn add(&mut self, event: &Event, id: usize, ordinal: u64) {
        let model = obtain(&mut self.models, event.model);
        if model.total.responses == 0 {
            model.first_seen = ordinal;
        }
        self.total.add(&event.value);
        self.roles[event.sub as usize].add(&event.value);
        model.total.add(&event.value);
        model.roles[event.sub as usize].add(&event.value);
        self.turns.record(event, id);
        model.turns.record(event, id);
    }
    fn finish(&mut self) {
        self.economics = std::mem::take(&mut self.turns).finish(&self.total);
        for m in self.models.values_mut() {
            m.economics = std::mem::take(&mut m.turns).finish(&m.total);
        }
    }
}

#[derive(Default, Debug)]
pub struct Agent {
    pub total: Totals,
    pub root: String,
    pub role: &'static str,
    pub days: Set<NaiveDate>,
}

#[derive(Default, Debug)]
pub struct BreakdownCell {
    pub total: Totals,
    /// Earliest selected event contributing to this cell, not clock time.
    pub first_seen: u64,
}

impl BreakdownCell {
    fn add(&mut self, value: &Totals, ordinal: u64) {
        if self.total.responses == 0 || ordinal < self.first_seen {
            self.first_seen = ordinal;
        }
        self.total.add(value);
    }

    /// Merging cells in key order must preserve their first source appearance.
    pub fn merge(&mut self, other: &Self) {
        if other.total.responses != 0 {
            self.add(&other.total, other.first_seen);
        }
    }
}

/// Trend buckets retain only the measures needed by both overview surfaces.
/// Accumulate roles independently so small costs survive a large sibling.
#[derive(Default, Clone, Copy, Debug)]
pub struct Measure {
    pub tokens: i64,
    pub usd: f64,
    pub unpriced: i64,
}

impl Measure {
    fn add(&mut self, t: &Totals) {
        self.tokens += t.total();
        self.usd += t.usd;
        self.unpriced += t.unpriced();
    }
}

pub type RoleSplit = [Measure; 2];

#[derive(Default, Debug)]
pub struct Day {
    pub roles: RoleSplit,
    pub hourly_roles: BTreeMap<(u32, i32), RoleSplit>,
    pub total: Totals,
    pub roots: Set<String>,
    pub subs: Set<String>,
    pub projects: ByName<BreakdownCell>,
    pub models: ByName<BreakdownCell>,
    pub hours: BTreeMap<u32, Totals>,
    // Key includes offset: two 01:00 hours during fall-back must not merge.
    pub occurrences: BTreeMap<(u32, i32), ByName<ByName<BreakdownCell>>>,
}

#[derive(Default, Debug)]
pub struct Usage {
    pub all: Group,
    pub projects: ByName<Group>,
    pub agents: ByName<Agent>,
    pub days: BTreeMap<NaiveDate, Day>,
    pub agent_roles: ByName<Totals>,
}

#[derive(Clone, Copy)]
pub enum RankBy {
    Tokens,
    ApiCost,
    Credits,
}

impl RankBy {
    // Rank before any view-specific cutoff. Ties use identity, never display text,
    // formatted amounts or insertion order. Partial amounts are known subtotals.
    fn ordered<T>(self, groups: &ByName<T>, total: impl Fn(&T) -> &Totals) -> Vec<(&str, &T)> {
        let mut rows: Vec<_> = groups.iter().map(|(k, v)| (k.as_str(), v)).collect();
        rows.sort_unstable_by(|(ka, a), (kb, b)| {
            let (x, y) = (total(a), total(b));
            let order = match self {
                Self::Tokens => y.total().cmp(&x.total()),
                Self::ApiCost => y.usd.total_cmp(&x.usd),
                Self::Credits => y.credits.total_cmp(&x.credits),
            };
            order.then_with(|| ka.cmp(kb))
        });
        rows
    }

    pub fn projects(self, data: &Usage) -> Vec<(&str, &Group)> {
        self.ordered(&data.projects, |g| &g.total)
    }

    pub fn models(self, data: &Usage) -> Vec<(&str, &Model)> {
        self.ordered(&data.all.models, |g| &g.total)
    }
}

impl Usage {
    pub fn by_tokens(&self) -> Vec<(&str, &Group)> {
        RankBy::Tokens.projects(self)
    }

    pub fn models(&self) -> Vec<(&str, &Model)> {
        RankBy::Tokens.models(self)
    }
}

pub fn summarize(db: &Connection, s: &Selection, prices: &Prices) -> Result<Usage> {
    summarize_interval(db, s, prices, false)
}

/// For a capture-causal interval, callers set both SQL bounds one microsecond
/// after the corresponding evidence endpoints. No chart-specific rule ever
/// changes the actual pricing instant or the selected calendar report.
pub fn summarize_interval(
    db: &Connection,
    s: &Selection,
    prices: &Prices,
    causal: bool,
) -> Result<Usage> {
    let tasks = tasks(db)?;
    let mut data = Usage::default();
    data.all.label = "All projects".into();
    visit(db, s, prices, |e| {
        // visit has already resolved inheritance, transitions and filters.
        // Each event adds one response, including unknown or free usage.
        let ordinal = data.all.total.responses;
        let id = data.projects.len();
        let p = obtain(&mut data.projects, &e.project.key);
        if p.total.responses == 0 {
            p.number = id;
            p.label = e.project.label.clone();
        }
        p.add(e, p.number, ordinal);
        data.all.add(e, p.number, ordinal);
        let t = (e.instant - Duration::microseconds(i64::from(causal))).with_timezone(&s.timezone);
        let date = t.date_naive();
        let day = data.days.entry(date).or_default();
        day.total.add(&e.value);
        day.hours.entry(t.hour()).or_default().add(&e.value);
        let slot = (t.hour(), t.offset().fix().local_minus_utc());
        day.roles[e.sub as usize].add(&e.value);
        day.hourly_roles.entry(slot).or_default()[e.sub as usize].add(&e.value);
        let cells = day.occurrences.entry(slot).or_default();
        obtain(obtain(cells, &e.project.key), e.model).add(&e.value, ordinal);
        let task = tasks.get(e.task).context("missing ledger task metadata")?;
        let agent = obtain(&mut data.agents, e.task);
        if agent.total.responses == 0 {
            agent.role = task.role();
            agent.root = task.root.clone();
        }
        agent.total.add(&e.value);
        obtain(&mut data.agent_roles, agent.role).add(&e.value);
        if agent.days.insert(date) {
            day.roots.insert(agent.root.clone());
            if task.sub {
                day.subs.insert(e.task.to_string());
            }
        }
        Ok(())
    })?;
    for day in data.days.values_mut() {
        day.finish_stacks();
    }
    data.all.finish();
    for p in data.projects.values_mut() {
        p.finish();
    }
    Ok(data)
}

impl Day {
    // The chart groups hourly project/model cells in encounter order, not
    // raw events and not alphabetical order. Regrouping floating-point sums
    // changes the rendered stacks. Economics and the daily totals stay raw.
    fn finish_stacks(&mut self) {
        let mut cells = Vec::new();
        for projects in self.occurrences.values() {
            for (project, models) in projects {
                for (name, cell) in models {
                    cells.push((project, name, cell));
                }
            }
        }
        cells.sort_unstable_by_key(|(_, _, cell)| cell.first_seen);
        for (project, name, cell) in cells {
            obtain(&mut self.projects, project).merge(cell);
            obtain(&mut self.models, name).merge(cell);
        }
    }
}

#[test]
fn daily_model_stack_keeps_two_stage_addition_and_first_seen_order() {
    let mut day = Day::default();
    for (index, project, cost) in [
        (0, "z", 1.),
        (1, "a", f64::EPSILON / 2.),
        (2, "a", f64::EPSILON / 2.),
        (3, "b", f64::EPSILON / 2.),
    ] {
        let value = Totals {
            responses: 1,
            usd: cost,
            ..Default::default()
        };
        let slot = day.occurrences.entry((8, 0)).or_default();
        obtain(obtain(slot, project), "model").add(&value, index);
        day.total.add(&value);
    }
    day.finish_stacks();
    assert_eq!(day.total.usd, 1.);
    assert_eq!(day.models["model"].total.usd, 1. + 2. * f64::EPSILON);
    assert_eq!(day.projects["a"].first_seen, 1);
    assert_eq!(day.models["model"].total.responses, 4);
}
