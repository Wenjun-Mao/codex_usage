//! Compute only requested anchors and weekly portions, without keeping a
//! Python-style checkpoint graph for every historical instant.
use crate::continuity::{Cursor, Event, Group, State};
use crate::quota::{Key, LIVE, Point, WEEK};
use anyhow::{Result, ensure};
use rustc_hash::FxHashMap;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Default)]
pub struct Cycle<'a> {
    pub first: Option<&'a Point>,
    pub recent: Vec<&'a Point>,
    pub count: usize,
    pub state: State<'a>,
}

impl<'a> Cycle<'a> {
    fn missing() -> Self {
        Self {
            state: State {
                boundary: "exact live anchor missing",
                ..State::default()
            },
            ..Self::default()
        }
    }

    fn resolve(
        &mut self,
        at: &'a Point,
        state: State<'a>,
        history: &[&'a Point],
        items: &[&'a Point],
        conflict: bool,
    ) {
        self.state.conflicts = state.conflicts;
        if conflict {
            self.state.boundary = "live anchor conflict";
            return;
        }
        if !items.iter().any(|p| p.same(at) && p.sources & LIVE != 0) {
            return;
        }
        let slice = &history[state.start..];
        self.state = state;
        self.count = slice.len();
        self.first = Some(if self.count == 1 { at } else { slice[0] });
        let first = slice.partition_point(|p| p.t < at.t - 86400.);
        self.recent.extend_from_slice(&slice[first..]);
        *self.recent.last_mut().unwrap() = at;
    }
}

struct Portion<'a> {
    first: &'a Point,
    last: &'a Point,
    state: State<'a>,
    conflict: bool,
}
type Observed = Vec<(f64, String, Value)>;

impl Portion<'_> {
    fn close(self, closure: &str, rows: &mut Observed) -> Result<()> {
        let Self {
            first,
            last,
            state,
            conflict,
        } = self;
        let reason = if conflict {
            "observation conflict"
        } else {
            state.boundary
        };
        let plan = if conflict { "" } else { state.plan };
        let bytes = serde_json::to_vec(&(&first.limit, first.dur, first.t, reason, plan))?;
        ensure!(bytes.is_ascii(), "non-ASCII series key");
        let name = format!("window:{:x}", Sha256::digest(bytes));
        let value = json!({"start":first.stamp,"end":last.stamp,"limit_id":first.limit,
            "duration_minutes":first.dur,"plan":plan,"boundary":reason,"ambiguous":conflict,
            "full_at":state.full,"corrections":state.corrections,"closure":closure,"partial":true});
        rows.push((last.t, name, value));
        Ok(())
    }
}

fn scan<'a>(
    points: &[&'a Point],
    events: &[Event<'a>],
    targets: &[(usize, &'a Point)],
    cycles: &mut [Cycle<'a>],
    observed: &mut Observed,
) -> Result<()> {
    let mut cursor = Cursor::new("");
    let mut known = false;
    let mut history = Vec::with_capacity(points.len());
    let mut open: Option<Portion> = None;
    let mut count = 0;
    for (i, items) in points.chunk_by(|a, b| a.t == b.t).enumerate() {
        let g = Group::from(items);
        if !known && !g.conflict && !g.point.plan.is_empty() {
            // First plan resolves prior unknowns only for this and later
            // origins. Already emitted portions and forecasts stay unchanged.
            known = true;
            cursor = Cursor::new(&g.point.plan);
            for (j, prior) in points[..count].chunk_by(|a, b| a.t == b.t).enumerate() {
                cursor.push(j, &Group::from(prior), events);
            }
        }
        count += items.len();
        cursor.push(i, &g, events);
        let s = cursor.state;
        history.push(g.point);
        for &(index, anchor) in targets {
            let cycle = &mut cycles[index];
            if anchor.t == g.point.t {
                cycle.resolve(anchor, s, &history, items, g.conflict);
            } else if anchor.t > g.point.t {
                cycle.state.conflicts = s.conflicts;
            }
        }
        if g.point.dur == Some(WEEK) {
            if let Some(w) = &mut open
                && (w.state.start, w.state.boundary, w.conflict)
                    == (s.start, s.boundary, g.conflict)
            {
                w.last = g.point;
                w.state = s;
            } else {
                if let Some(w) = open.take() {
                    w.close(s.boundary, observed)?;
                }
                open = Some(Portion {
                    first: g.point,
                    last: g.point,
                    state: s,
                    conflict: g.conflict,
                });
            }
        }
    }
    if let Some(w) = open {
        w.close("ongoing", observed)?;
    }
    Ok(())
}

pub fn prepare<'a>(points: &[&'a Point], anchors: &'a [Point]) -> Result<(Vec<Cycle<'a>>, Value)> {
    let mut series: FxHashMap<Key, Vec<&Point>> = FxHashMap::default();
    let mut plans: FxHashMap<&str, Vec<Event>> = FxHashMap::default();
    let mut targets: FxHashMap<Key, Vec<(usize, &Point)>> = FxHashMap::default();
    let mut cycles = Vec::new();
    for (i, a) in anchors.iter().enumerate() {
        cycles.push(Cycle::missing());
        targets.entry(a.key()).or_default().push((i, a));
    }
    // Avoid repeatedly growing a multi-megabyte allocation from a handful
    // of entries. Bounds follow the observed distribution, not the product
    // of the number of series and the total history length.
    let mut counts = FxHashMap::default();
    let mut by_limit = FxHashMap::default();
    for &p in points {
        if p.dur == Some(WEEK) || targets.contains_key(&p.key()) {
            *counts.entry(p.key()).or_insert(0usize) += 1;
        }
        if !p.plan.is_empty() {
            *by_limit.entry(p.limit.as_str()).or_insert(0usize) += 1;
        }
    }
    for &p in points {
        if p.dur == Some(WEEK) || targets.contains_key(&p.key()) {
            series
                .entry(p.key())
                .or_insert_with(|| Vec::with_capacity(counts[&p.key()]))
                .push(p);
        }
        if !p.plan.is_empty() {
            plans
                .entry(&p.limit)
                .or_insert_with(|| Vec::with_capacity(by_limit[p.limit.as_str()]))
                .push(p);
        }
    }
    for events in plans.values_mut() {
        // Calibration is already chronological. Only equal-time runs need a tie break.
        for run in events.chunk_by_mut(|a, b| a.t == b.t) {
            run.sort_by(|a, b| a.plan.cmp(&b.plan));
        }
        events.dedup_by(|a, b| a.t == b.t && a.plan == b.plan);
    }
    let mut observed = Vec::new();
    for (key, items) in series {
        scan(
            &items,
            plans.get(key.0).map_or(&[], Vec::as_slice),
            targets.get(&key).map_or(&[], Vec::as_slice),
            &mut cycles,
            &mut observed,
        )?;
    }
    observed.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    let windows = observed.into_iter().map(|(_, k, v)| (k, v)).collect();
    Ok((cycles, Value::Object(windows)))
}

pub fn weekly(
    now: i64,
    status: &Value,
    anchors: &[Point],
    cycles: &[Cycle],
) -> (Value, &'static str) {
    let mut active: Vec<(usize, &Point)> = vec![];
    for (i, a) in anchors
        .iter()
        .enumerate()
        .filter(|(_, a)| a.dur == Some(WEEK))
    {
        if let Some(entry) = active.iter_mut().find(|(_, b)| {
            a.limit == b.limit
                && a.stamp == b.stamp
                && a.plan == b.plan
                && a.used == b.used
                && a.reset == b.reset
                && a.credits == b.credits
        }) {
            *entry = (i, a);
        } else {
            active.push((i, a));
        }
    }
    if active.is_empty() {
        return (Value::Null, "weekly live evidence unavailable");
    }
    if active.len() > 1 {
        return (Value::Null, "ambiguous active weekly series");
    }
    let (i, a) = active[0];
    let c = &cycles[i];
    let age = now as f64 - a.t;
    let reason = if age > 3600. {
        "stale weekly anchor"
    } else if age < 0. {
        "future weekly anchor"
    } else if status["probe_status"] != "fresh" {
        "weekly live probe incomplete or failed"
    } else if a.reset.is_none_or(|r| r <= now) {
        "weekly reset deadline elapsed or unavailable"
    } else if c.first.is_none() {
        c.state.boundary
    } else {
        ""
    };
    if !reason.is_empty() {
        return (Value::Null, reason);
    }
    (
        json!({"start":c.first.unwrap().stamp,"end":a.stamp,"limit_id":a.limit,
        "duration_minutes":a.dur,"plan":c.state.plan,"boundary":c.state.boundary,
        "full_at":c.state.full,"corrections":c.state.corrections}),
        "",
    )
}
