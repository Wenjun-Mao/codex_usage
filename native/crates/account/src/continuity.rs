//! Independent live-pace continuity. A plan event from any duration applies
//! to its whole limit, but only up to the origin being evaluated.
use crate::quota::Point;

#[derive(Clone, Copy)]
pub struct Group<'a> {
    pub point: &'a Point,
    pub(crate) reset: Option<i64>,
    pub(crate) credits: Option<i64>,
    pub conflict: bool,
    pub full: bool,
}

impl<'a> Group<'a> {
    pub fn from(items: &[&'a Point]) -> Self {
        let first = items[0];
        let mut g = Self {
            point: first,
            reset: first.reset,
            credits: first.credits,
            conflict: false,
            full: first.used >= 100.,
        };
        let (mut min, mut max) = (
            first.reset.unwrap_or(i64::MAX),
            first.reset.unwrap_or(i64::MIN),
        );
        for &p in &items[1..] {
            g.conflict |= p.used != first.used;
            g.full |= p.used >= 100.;
            if !p.plan.is_empty() {
                g.conflict |= !g.point.plan.is_empty() && g.point.plan != p.plan;
                g.point = p;
            } else if g.point.plan.is_empty() {
                g.point = p;
            }
            if let Some(c) = p.credits {
                g.conflict |= g.credits.is_some_and(|x| x != c);
                g.credits = Some(c);
            }
            if let Some(r) = p.reset {
                min = min.min(r);
                max = max.max(r);
                g.reset = Some(r);
                g.conflict |= max - min > 60;
            }
        }
        g
    }
}

#[derive(Default)]
pub(crate) struct Continuity {
    used: Option<f64>,
    pub(crate) reset: Option<(i64, f64)>,
    pub(crate) credits: Option<i64>,
}

impl Continuity {
    pub(crate) fn push(&mut self, g: &Group) -> &'static str {
        let p = g.point;
        let reason = if let Some(((old, seen), new)) = self.reset.zip(g.reset)
            && seen < old as f64
            && old as f64 <= p.t
            && new > old + 60
        {
            "scheduled reset"
        } else if self.credits.zip(g.credits).is_some_and(|(a, b)| b < a) {
            "reset credit decrease"
        } else if self
            .reset
            .zip(g.reset)
            .is_some_and(|((a, _), b)| a.abs_diff(b) > 60)
        {
            "deadline rebase"
        } else if self.used.is_some_and(|old| old - p.used >= 5.) {
            "unknown boundary"
        } else {
            ""
        };
        if !reason.is_empty() {
            *self = Self::default();
        }
        if let Some(r) = g.reset {
            self.reset = Some((r, p.t));
        }
        if g.credits.is_some() {
            self.credits = g.credits;
        }
        self.used = Some(p.used);
        reason
    }
}

#[derive(Clone, Copy, Default)]
pub struct State<'a> {
    pub start: usize,
    pub boundary: &'static str,
    pub conflicts: usize,
    pub gap: f64,
    pub corrections: usize,
    pub full: Option<f64>,
    pub plan: &'a str,
}

#[derive(Default)]
pub struct Cursor<'a> {
    pub state: State<'a>,
    known: &'a str,
    plan_pos: usize,
    previous: Option<&'a Point>,
    conflict: bool,
    continuity: Continuity,
}

pub type Event<'a> = &'a Point;

impl<'a> Cursor<'a> {
    pub fn new(plan: &'a str) -> Self {
        Self {
            known: plan,
            state: State {
                boundary: "left censored",
                ..State::default()
            },
            ..Self::default()
        }
    }

    pub fn push(&mut self, idx: usize, g: &Group<'a>, events: &[Event<'a>]) {
        let s = &mut self.state;
        let p = g.point;
        if g.full && s.full.is_none() {
            s.full = Some(p.t);
        }
        if g.conflict {
            s.conflicts += 1;
            self.conflict = true;
            return;
        }
        let mut reason = if self.conflict {
            "observation conflict"
        } else if !p.plan.is_empty() && !self.known.is_empty() && p.plan != self.known {
            "plan change"
        } else {
            ""
        };
        while let Some(&point) = events.get(self.plan_pos)
            && point.t <= p.t
        {
            let (t, plan) = (point.t, point.plan.as_str());
            if self
                .previous
                .is_some_and(|old| t > old.t && plan != self.known)
            {
                reason = "plan change";
            }
            self.plan_pos += 1;
        }
        if self.plan_pos > 0 {
            let point = events[self.plan_pos - 1];
            let (last, plan) = (point.t, point.plan.as_str());
            s.plan = if self.plan_pos > 1 && events[self.plan_pos - 2].t == last {
                ""
            } else {
                plan
            };
        }
        let supported = self.continuity.push(g);
        if reason.is_empty() {
            reason = supported;
        } else {
            self.continuity = Continuity::default();
            self.continuity.push(g);
        }
        if !reason.is_empty() {
            if reason != "observation conflict" || !supported.is_empty() {
                s.full = g.full.then_some(p.t);
            }
            s.start = idx;
            s.boundary = reason;
            s.gap = 0.;
            s.corrections = 0;
        } else if let Some(old) = self.previous {
            s.gap = s.gap.max(p.t - old.t);
            s.corrections += usize::from(p.used < old.used);
        }
        if !p.plan.is_empty() {
            self.known = &p.plan;
        }
        self.previous = Some(p);
        self.conflict = false;
    }
}
