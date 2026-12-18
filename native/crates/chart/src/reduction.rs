use crate::calendar::{Span, US, local, micros, seconds};
use anyhow::Result;
use chrono_tz::Tz;
use std::collections::{BTreeMap, BTreeSet};
use usage_account::{Account, Point};

#[derive(Clone, Copy)]
pub struct Sample<T> {
    pub order: usize,
    pub at: i64,
    pub point: T,
    pub boundary: bool,
    pub conflict: bool,
    // Weekly percentages are nonnegative; their IEEE bits have the
    // same ordering. Balances are exact integer multiples of 10^-18.
    pub value: Option<i128>,
}

struct Bin<T> {
    first: Sample<T>,
    last: Sample<T>,
    min: Sample<T>,
    max: Sample<T>,
}

impl<T: Copy> Bin<T> {
    fn new(p: Sample<T>) -> Self {
        Self {
            first: p,
            last: p,
            min: p,
            max: p,
        }
    }
    fn push(&mut self, p: Sample<T>) {
        let key = (p.at, p.order);
        if key < (self.first.at, self.first.order) {
            self.first = p;
        }
        if key > (self.last.at, self.last.order) {
            self.last = p;
        }
        if let Some(v) = p.value {
            if self
                .min
                .value
                .is_none_or(|a| (v, key) < (a, (self.min.at, self.min.order)))
            {
                self.min = p;
            }
            if self
                .max
                .value
                .is_none_or(|a| v > a || v == a && key < (self.max.at, self.max.order))
            {
                self.max = p;
            }
        }
    }
    fn emit(self, mut accept: impl FnMut(Sample<T>)) {
        // Boundaries were already emitted independently of bin membership.
        // Among equal timestamps the first insertion wins: boundary,
        // bucket endpoints, then finite extrema (not arbitrary source order).
        let chosen = [self.first, self.last, self.min, self.max];
        for (i, p) in chosen.iter().enumerate() {
            if !p.boundary && !chosen[..i].iter().any(|v| v.order == p.order) {
                accept(*p);
            }
        }
    }
}

// Two successive time resolutions: 24 per local day and 180 across
// the visible domain. No retained per-day history: a boundary enters
// the visible pass immediately, ordinary extrema when the day bin closes.
pub struct Reduction<T> {
    tz: Tz,
    day: Span,
    domain: Span,
    bin: Option<(i64, Bin<T>)>,
    pending: Option<Sample<T>>,
    visible: BTreeMap<u8, Bin<T>>,
    inserted: usize,
    out: Vec<Sample<T>>,
}
impl<T: Copy> Reduction<T> {
    pub fn new(tz: Tz, domain: Span) -> Self {
        Self {
            tz,
            domain,
            day: Span { start: 0, end: 0 },
            bin: None,
            pending: None,
            visible: BTreeMap::new(),
            inserted: 0,
            out: vec![],
        }
    }
    pub fn push(&mut self, mut p: Sample<T>, breaks: impl FnOnce(T, T) -> bool) -> Result<()> {
        if let Some(mut old) = self.pending.take() {
            p.order = old.order + 1;
            if breaks(old.point, p.point) {
                old.boundary = true;
                p.boundary = true;
            }
            self.close(old)?;
        }
        self.pending = Some(p);
        Ok(())
    }
    fn close(&mut self, p: Sample<T>) -> Result<()> {
        if !self.domain.contains(p.at) {
            return Ok(());
        }
        if !self.day.contains(p.at) {
            self.day = Span::day(local(p.at, self.tz).date_naive(), self.tz)?;
        }
        let index = self.day.start + ((self.day.meter_fraction(p.at) * 24.) as i64).min(23);
        if self.bin.as_ref().is_some_and(|(i, _)| *i != index) {
            self.flush();
        }
        self.bin
            .get_or_insert_with(|| (index, Bin::new(p)))
            .1
            .push(p);
        if p.boundary {
            self.retain(p);
        }
        Ok(())
    }
    fn flush(&mut self) {
        if let Some((_, bin)) = self.bin.take() {
            bin.emit(|p| self.retain(p));
        }
    }
    fn retain(&mut self, mut p: Sample<T>) {
        if p.conflict || p.value.is_none() {
            return;
        }
        p.order = self.inserted;
        self.inserted += 1;
        if p.boundary {
            self.out.push(p);
        }
        let index = ((self.domain.meter_fraction(p.at) * 180.) as u8).min(179);
        self.visible
            .entry(index)
            .or_insert_with(|| Bin::new(p))
            .push(p);
    }
    pub fn finish(mut self) -> Result<Vec<Sample<T>>> {
        if let Some(p) = self.pending.take() {
            self.close(p)?;
        }
        self.flush();
        for bin in self.visible.into_values() {
            bin.emit(|p| self.out.push(p));
        }
        self.out.sort_by_key(|p| p.at);
        Ok(self.out)
    }
}

fn differs(a: &Point, b: &Point) -> bool {
    a.plan != b.plan
        || a.dur != b.dur
        || a.used != b.used
        || a.reset != b.reset
        || a.credits != b.credits
}
fn breaks(a: &Point, b: &Point) -> bool {
    a.plan != b.plan || a.reset != b.reset || b.used < a.used || a.t == b.t && differs(a, b)
}
fn sample(p: &Point, conflict: bool) -> Sample<&Point> {
    Sample {
        order: 0,
        at: micros(p.t),
        point: p,
        boundary: conflict,
        conflict: conflict || p.plan.is_empty(),
        value: Some(p.used.abs().to_bits() as i128),
    }
}

// Account points are forward-only. Search disjoint, widening slices
// backwards. Keep only the nearest predecessor per weekly limit.
struct Predecessors<'a> {
    end: i64,
    width: i64,
    nearest: BTreeMap<&'a str, &'a Point>,
}
impl<'a> Predecessors<'a> {
    fn get(&mut self, account: &'a Account, limit: &str) -> Option<&'a Point> {
        while !self.nearest.contains_key(limit) && self.end > i64::MIN {
            let from = self.end.saturating_sub(self.width);
            for p in account.points(seconds(from), seconds(self.end)) {
                if p.dur == Some(10080) {
                    let entry = self.nearest.entry(&p.limit).or_insert(p);
                    if p.t >= entry.t {
                        *entry = p;
                    }
                }
            }
            self.end = from;
            self.width = self.width.saturating_mul(8);
        }
        self.nearest.get(limit).copied()
    }
}

// The plot and the raw disclosure use the same conflict test, but only
// the plot drops duplicate occurrences of a reading.
pub fn readings<'a>(
    account: &'a Account,
    domain: Span,
    mut visit: impl FnMut(&'a Point, bool, bool) -> Result<()>,
) -> Result<()> {
    let mut iter = account
        .points(seconds(domain.start), seconds(domain.end))
        .peekable();
    let mut run = Vec::new();
    while let Some(first) = iter.next() {
        run.clear();
        run.push(first);
        while iter.peek().is_some_and(|p| p.t == first.t) {
            run.push(iter.next().unwrap());
        }
        // Most stamps are singletons or a primary/secondary pair. Avoid
        // allocating trees there, but bound work for dense recovery runs.
        if run.len() <= 8 {
            for (i, &p) in run.iter().enumerate() {
                let duplicate = run[..i].iter().any(|a| a.sources == p.sources && a.same(p));
                let ambiguous = run.iter().any(|a| a.limit == p.limit && differs(a, p));
                visit(p, ambiguous, duplicate)?;
            }
            continue;
        }
        let mut by_limit = BTreeMap::new();
        for &p in &run {
            let (prior, conflict) = by_limit.entry(&p.limit).or_insert((p, false));
            *conflict |= differs(prior, p);
        }
        let mut seen = BTreeSet::new();
        for &p in &run {
            let identity = (
                &p.stamp,
                &p.limit,
                &p.slot,
                &p.plan,
                p.dur,
                p.used.abs().to_bits(),
                p.reset,
                p.credits,
                p.sources,
            );
            visit(p, by_limit[&p.limit].1, !seen.insert(identity))?;
        }
    }
    Ok(())
}

pub fn weekly<'a>(
    account: &'a Account,
    domain: Span,
    tz: Tz,
) -> Result<(Vec<Sample<&'a Point>>, bool)> {
    let mut streams = BTreeMap::new();
    let mut paint_order = Vec::new();
    let mut previous = Predecessors {
        end: domain.start,
        width: 3600 * US,
        nearest: BTreeMap::new(),
    };
    let mut conflict = false;
    readings(account, domain, |p, ambiguous, duplicate| {
        conflict |= ambiguous;
        // Conflicts are never drawn, but their final raw occurrence can
        // still mark the next reading as a reset or downward correction.
        if p.dur != Some(10080) || (duplicate && !ambiguous) {
            return Ok(());
        }
        let (stream, visible) = match streams.entry(p.limit.as_str()) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                let mut r = Reduction::new(tz, domain);
                if let Some(prior) = previous.get(account, &p.limit) {
                    r.push(sample(prior, false), breaks)?;
                }
                e.insert((r, false))
            }
        };
        // The stable time sort preserves first visible series order at ties.
        // This determines which coincident SVG marker receives pointer input.
        let point = sample(p, ambiguous);
        if !*visible && !point.conflict {
            paint_order.push(p.limit.as_str());
            *visible = true;
        }
        stream.push(point, breaks)
    })?;
    let mut out = Vec::new();
    if paint_order.is_empty() {
        return Ok((out, conflict));
    }
    let mut successors = BTreeMap::new();
    for p in account.points(seconds(domain.end), f64::INFINITY) {
        if p.dur == Some(10080) && streams.contains_key(p.limit.as_str()) {
            successors.entry(p.limit.as_str()).or_insert(p);
            if successors.len() == streams.len() {
                break;
            }
        }
    }
    for limit in paint_order {
        let (mut stream, _) = streams.remove(limit).expect("registered weekly series");
        if let Some(next) = successors.get(limit) {
            stream.push(sample(next, false), breaks)?;
        }
        out.extend(stream.finish()?);
    }
    out.sort_by_key(|p| p.at);
    Ok((out, conflict))
}
