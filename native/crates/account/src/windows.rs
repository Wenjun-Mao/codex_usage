//! Reset segmentation and the deferred-history allowance projection.
use crate::calendar::{micros, seconds};
use crate::estimate::{Gates, estimate};
use crate::prices::Prefix;
use crate::quota::{Key, Point};
use anyhow::Result;
use rustc_hash::FxHashMap;
use serde_json::{Value, json};

fn boundary(a: &Point, b: &Point) -> &'static str {
    let drop = a.used - b.used;
    if drop > 0. && drop <= 1. {
        return "correction";
    }
    let reset = a
        .reset
        .zip(b.reset)
        .is_some_and(|(x, y)| a.t < x as f64 && x as f64 <= b.t && y > x + 60);
    let paid = a.credits.zip(b.credits).is_some_and(|(x, y)| y < x);
    if drop <= 0. {
        if reset { "scheduled-compatible" } else { "" }
    } else if drop < 5. && !(reset || paid) {
        "correction"
    } else if reset {
        "scheduled-compatible"
    } else if paid {
        "banked-reset-compatible"
    } else {
        "early/unknown"
    }
}

struct Window<'a> {
    points: Vec<&'a Point>,
    plan: &'a str,
    closure: &'static str,
    corrections: usize,
    ambiguous: bool,
    full: Option<&'a Point>,
}

impl<'a> Window<'a> {
    fn new(plan: &'a str, ambiguous: bool) -> Self {
        Self {
            plan,
            points: vec![],
            closure: "ongoing",
            corrections: 0,
            ambiguous,
            full: None,
        }
    }
    fn summarize(&self, prices: &Prefix, complete: bool) -> Value {
        let n = self
            .points
            .iter()
            .position(|p| p.used >= 100. || self.full.is_some_and(|f| p.t >= f.t))
            .unwrap_or(self.points.len());
        let eligible = &self.points[..n];
        let completed = !matches!(self.closure, "ongoing" | "identity-change");
        let (estimate, priced) = estimate(
            eligible,
            prices,
            Gates {
                complete,
                completed,
                ambiguous: self.ambiguous,
            },
        );
        let first = self.points[0];
        json!({"limit_id":first.limit,"plan":self.plan,"duration_minutes":first.dur,
               "start":first.stamp,"end":self.points.last().unwrap().stamp,
               "completed":completed,"closure":self.closure,"reported_full_at":self.full.map(|p|&p.stamp),
               "corrections":self.corrections,"estimate":estimate,"fully_priced":priced,
               "fit_end":eligible.last().map(|p|&p.stamp),"excluded_observations":self.points.len()-n,
               "coverage_complete":complete,"points":[]})
    }
}

// Unknown runs between unlike known plans remain unknown. The assigned
// identity must never modify a point's original plan or confidence.
fn resolve<'a>(series: &[&'a Point]) -> impl Iterator<Item = &'a str> {
    let mut previous = "";
    let mut end = 0;
    let mut chosen = "";
    series.iter().enumerate().map(move |(i, &point)| {
        if !point.plan.is_empty() {
            previous = point.plan.as_str();
            return previous;
        }
        if i >= end {
            end = i + 1;
            while end < series.len() && series[end].plan.is_empty() {
                end += 1;
            }
            let next = series.get(end).map_or("", |p| p.plan.as_str());
            chosen = if previous.is_empty() {
                next
            } else if next.is_empty() || next == previous {
                previous
            } else {
                ""
            };
        }
        chosen
    })
}

pub fn summaries(points: &[&Point], prices: &Prefix, complete: bool) -> Vec<Value> {
    included(points, prices, complete, |_| {})
}

pub(crate) fn included<'a>(
    points: &[&'a Point],
    prices: &Prefix,
    complete: bool,
    mut observe: impl FnMut(&[&'a Point]),
) -> Vec<Value> {
    let mut positions = FxHashMap::default();
    let mut series: Vec<Vec<&Point>> = vec![];
    let mut ordered = points.to_vec();
    ordered.sort_by(|a, b| a.stamp.cmp(&b.stamp).then_with(|| a.slot.cmp(&b.slot)));
    let mut limits = FxHashMap::default();
    for &p in &ordered {
        *limits.entry(p.limit.as_str()).or_insert(0usize) += 1;
    }
    for p in ordered {
        let pos = *positions.entry(&p.limit).or_insert_with(|| {
            series.push(Vec::with_capacity(limits[p.limit.as_str()]));
            series.len() - 1
        });
        series[pos].push(p);
    }
    let mut windows: Vec<Window> = Vec::new();
    let mut candidates: Vec<(f64, Key, usize)> = Vec::new();
    for items in series {
        let mut active: FxHashMap<Option<i64>, usize> = FxHashMap::default();
        let mut prior = None;
        let plans = resolve(&items);
        for (&p, plan) in items.iter().zip(plans) {
            if prior.is_some_and(|prev| prev != plan) {
                for &old in active.values() {
                    windows[old].closure = "identity-change";
                }
                active.clear();
            }
            prior = Some(plan);
            let id = active.entry(p.dur).or_insert_with(|| {
                windows.push(Window::new(plan, false));
                windows.len() - 1
            });
            let old = &mut windows[*id];
            if let Some(&prev) = old.points.last() {
                if prev.stamp == p.stamp {
                    old.ambiguous |= prev.used != p.used;
                    if p.used >= 100. && old.full.is_none() {
                        old.full = Some(p);
                    }
                    continue;
                }
                match boundary(prev, p) {
                    "" => (),
                    "correction" => old.corrections += 1,
                    reason => {
                        old.closure = reason;
                        old.ambiguous |= reason == "early/unknown";
                        candidates.push((p.t, p.key(), *id));
                        *id = windows.len();
                        windows.push(Window::new(plan, reason == "early/unknown"));
                    }
                }
            }
            let w = &mut windows[*id];
            if p.used >= 100. && w.full.is_none() {
                w.full = Some(p);
            }
            w.points.push(p);
        }
    }
    for &(t, key, index) in &candidates {
        if windows[index].closure == "early/unknown"
            && candidates
                .iter()
                .any(|&(s, k, _)| key != k && (s - t).abs() <= 60.)
        {
            windows[index].closure = "global-reset-compatible";
        }
    }
    windows.sort_by_key(|w| &w.points.last().unwrap().stamp);
    windows
        .iter()
        .map(|w| {
            observe(&w.points);
            w.summarize(prices, complete)
        })
        .collect()
}

pub(crate) fn valid(w: &Value) -> bool {
    w["fully_priced"] == true
        && w["estimate"]["value"]
            .as_f64()
            .is_some_and(|v| v.is_finite() && v > 0.)
        && matches!(
            w["estimate"]["confidence"].as_str(),
            Some("High" | "Medium" | "Low/provisional")
        )
}

fn series(w: &Value, p: &Value) -> bool {
    ["limit_id", "plan", "duration_minutes"]
        .iter()
        .all(|k| w[k] == p[k])
}

pub fn reference(windows: &[Value], anchor: &Point, plan: &str) -> Result<Value> {
    if !plan.is_empty() && anchor.dur.is_some() {
        let mut previous = false;
        for w in windows.iter().rev() {
            if w["limit_id"] != anchor.limit
                || w["duration_minutes"].as_i64() != anchor.dur
                || w["plan"] != plan
                || seconds(micros(w["end"].as_str().unwrap())?) > anchor.t
            {
                continue;
            }
            if valid(w) {
                return Ok(json!({"value":w["estimate"]["value"],"start":w["start"],
                    "end":w["fit_end"].as_str().or(w["end"].as_str()),
                    "available_at":w["end"],"plan":plan,"confidence":w["estimate"]["confidence"],
                    "previous":previous}));
            }
            previous = true;
        }
    }
    Ok(Value::Null)
}

pub fn report(windows: Vec<Value>, status: Value, credits: Value, paces: Vec<Value>) -> Value {
    let qualified = windows
        .iter()
        .filter(|w| {
            w["completed"] == true
                && matches!(
                    w["estimate"]["confidence"].as_str(),
                    Some("High" | "Medium")
                )
        })
        .collect::<Vec<_>>();
    let history = windows
        .iter()
        .rev()
        .filter(|w| valid(w))
        .collect::<Vec<_>>();
    let headline = windows
        .last()
        .and_then(|last| history.iter().copied().find(|w| series(w, last)));
    let previous = headline.is_some_and(|w| !std::ptr::eq(w, windows.last().unwrap()));
    json!({"status":status,"credits":credits,"paces":paces,"windows":windows,
        "qualified":qualified,"headline":headline,"headline_previous":previous,
        "history":history,"history_deferred":true})
}
