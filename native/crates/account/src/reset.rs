//! Reset ownership is determined only by the primary live meter. Task
//! observations can refine a boundary, not start a new billing period.
use crate::calendar::{micros, seconds};
use crate::continuity::Group;
use crate::history::Bucket;
use crate::prices::Prefix;
use crate::quota::{Key, LIVE, Point, WEEK};
use crate::windows;
use anyhow::Result;
use serde_json::{Value, json};

fn primary<'a>(points: &[&'a Point], anchors: &'a [Point]) -> Option<Key<'a>> {
    let choose = |p: &Key| (-p.1.unwrap_or(0), p.0 != "codex", p.0.to_string());
    anchors
        .iter()
        .filter(|a| a.dur == Some(WEEK))
        .map(Point::key)
        .min_by_key(choose)
        .or_else(|| {
            anchors
                .iter()
                .filter(|a| a.dur.is_some_and(|d| d != 0))
                .map(Point::key)
                .min_by_key(choose)
        })
        .or_else(|| {
            points
                .iter()
                .filter(|p| p.sources & LIVE != 0 && p.dur == Some(WEEK))
                .map(|p| p.key())
                .min_by_key(choose)
        })
}

fn refine(earliest: f64, group: &Group, evidence: &[&Point]) -> f64 {
    let end = group.point.t;
    let Some(reset) = group.reset else { return end };
    if earliest >= end || group.point.plan.is_empty() {
        return end;
    }
    let slice = &evidence
        [evidence.partition_point(|p| p.t <= earliest)..evidence.partition_point(|p| p.t <= end)];
    for simultaneous in slice.chunk_by(|a, b| a.t == b.t) {
        let g = Group::from(simultaneous);
        if !g.conflict
            && g.reset.is_some_and(|r| r.abs_diff(reset) <= 60)
            && g.point.plan == group.point.plan
            && g.point.used <= group.point.used + 1.
        {
            return g.point.t;
        }
    }
    end
}

fn confirmed(group: &Group, previous: &Group, future: &[(Group, bool)], anchor: bool) -> bool {
    if anchor {
        return true;
    }
    let next = future
        .iter()
        .map(|(g, _)| g)
        .find(|g| !g.conflict && g.reset.is_some() && g.point.plan == group.point.plan);
    !next.is_some_and(|g| {
        g.reset
            .zip(previous.reset)
            .is_some_and(|(a, b)| a.abs_diff(b) <= 60)
            && g.point.used >= previous.point.used - 1.
    })
}

#[derive(Default)]
struct Meter {
    deadline: Option<(f64, f64)>,
    credits: Option<(f64, f64)>,
}

impl Meter {
    fn transition(
        &self,
        previous: &Group,
        g: &Group,
        confirmed: bool,
        plan: bool,
    ) -> Option<(&'static str, f64, Option<f64>)> {
        let pair = previous.reset.zip(g.reset);
        let changed = pair.is_some_and(|(a, b)| a.abs_diff(b) > 60);
        let restarted =
            previous.point.used.max(self.deadline.map_or(0., |p| p.1)) - g.point.used > 1.;
        let credit = previous.credits.zip(g.credits).is_some_and(|(a, b)| b < a);
        let credits_restarted = self.credits.is_some_and(|(_, m)| m - g.point.used > 1.);
        let scheduled = changed
            && pair.is_some_and(|(a, b)| {
                b > a && a as f64 <= g.point.t && self.deadline.is_some_and(|(t, _)| t < a as f64)
            });
        if plan {
            return Some(("plan change", previous.point.t, None));
        }
        if !(confirmed && (changed && restarted || credit && credits_restarted || scheduled)) {
            return None;
        }
        if scheduled && !credit {
            let (a, b) = pair.unwrap();
            let exact = (b - a <= g.point.dur.unwrap() * 60 + 60).then_some(a as f64);
            return Some(("scheduled reset", previous.point.t, exact));
        }
        let earliest = if previous.point.used - g.point.used > 1. {
            previous.point.t
        } else if changed && restarted {
            self.deadline.unwrap().0
        } else {
            self.credits.unwrap().0
        };
        Some(("early reset", earliest, None))
    }
}

pub fn detect(points: &[&Point], anchors: &[Point], through: Option<f64>) -> Vec<Bucket> {
    let Some(key) = primary(points, anchors) else {
        return vec![];
    };
    let raw: Vec<_> = points.iter().copied().filter(|p| p.key() == key).collect();
    let live: Vec<_> = raw
        .iter()
        .copied()
        .filter(|p| p.sources & LIVE != 0)
        .collect();
    let groups: Vec<_> = live
        .chunk_by(|a, b| a.t == b.t)
        .map(|s| {
            (
                Group::from(s),
                s.iter().any(|p| anchors.iter().any(|a| a.same(p))),
            )
        })
        .collect();
    let mut periods: Vec<Bucket> = Vec::new();
    let mut meter = Meter::default();
    let mut previous: Option<Group> = None;
    let mut disputed = Vec::new();
    for (index, &(original, anchor)) in groups.iter().enumerate() {
        let p = original.point;
        if original.conflict {
            disputed.push(p.t);
            continue;
        }
        let mut g = original;
        let mut reason = "first capture";
        let mut edge = Value::Null;
        if let (Some(prev), Some(old)) = (previous, periods.last_mut()) {
            let fields = &mut old.fields;
            if fields["plan"] == "" && !p.plan.is_empty() {
                fields["plan"] = json!(p.plan)
            }
            let plan = !p.plan.is_empty() && fields["plan"] != "" && fields["plan"] != p.plan;
            if !plan {
                g.reset = g.reset.or(prev.reset);
                g.credits = g.credits.or(prev.credits);
            }
            let ok = confirmed(&g, &prev, &groups[index + 1..], anchor);
            if let Some((label, before, exact)) = meter.transition(&prev, &g, ok, plan) {
                reason = label;
                g = original;
                meter = Meter::default();
                let latest = exact.unwrap_or_else(|| refine(before, &g, &raw));
                edge = json!({"kind":reason,"earliest":exact.unwrap_or(before),"latest":latest});
                fields[if plan {
                    "identity_closure"
                } else {
                    "reset_closure"
                }] = edge.clone();
                fields["end"] = latest.into();
                fields["ended_by"] = label.into();
            }
        }
        if periods.is_empty() || !edge.is_null() {
            let plan = reason == "plan change";
            periods.push(Bucket::new(json!({
                "limit_id":p.limit,"duration_minutes":p.dur,"plan":p.plan,
                "boundary":reason,"reset_opening":(!plan).then_some(&edge),"reset_closure":null,
                "identity_opening":plan.then_some(&edge),"identity_closure":null,
                "start":edge["latest"].as_f64().unwrap_or(p.t),"end":p.t,
                "observed_start":p.t,"observed_end":p.t,"current":false,"next_reset":null,
                "ended_by":"","uncertain":false,"deadlines":[],"meter_start":p.used,
                "meter_end":p.used,"saturated_at":null
            })));
        }
        let a = &mut periods.last_mut().unwrap().fields;
        if let Some(reset) = g.reset {
            let deadlines = a["deadlines"].as_array_mut().unwrap();
            if !deadlines.contains(&reset.into()) {
                deadlines.push(reset.into())
            }
        }
        a["observed_end"] = p.t.into();
        a["end"] = p.t.into();
        a["meter_end"] = p.used.into();
        if p.used >= 100. && a["saturated_at"].is_null() {
            a["saturated_at"] = p.t.into()
        }
        if anchor {
            a["current"] = true.into();
            a["next_reset"] = json!(g.reset.filter(|&r| r as f64 > p.t));
        }
        if original.reset.is_some() {
            meter.deadline = Some((p.t, p.used))
        }
        if original.credits.is_some() {
            meter.credits = Some((p.t, p.used))
        }
        previous = Some(g);
    }
    for a in &mut periods {
        if a.fields["current"] == true
            && let Some(t) = through
        {
            a.fields["end"] = a.fields["end"].as_f64().unwrap().max(t).into();
        }
    }
    let starts: Vec<_> = periods
        .iter()
        .map(|p| p.fields["start"].as_f64().unwrap())
        .collect();
    for (i, &p) in points.iter().enumerate().filter(|(_, p)| p.key() == key) {
        let live = p.sources & LIVE != 0;
        if live && disputed.binary_search_by(|t| t.total_cmp(&p.t)).is_ok() {
            continue;
        }
        let Some(id) = starts.partition_point(|&s| s <= p.t).checked_sub(1) else {
            continue;
        };
        let a = &periods[id].fields;
        let close = &a["reset_closure"];
        if !close.is_null()
            && p.reset.is_none()
            && close["earliest"].as_f64().unwrap() < p.t
            && p.t < close["latest"].as_f64().unwrap()
        {
            continue;
        }
        if p.t > a["end"].as_f64().unwrap() && close.is_null() && a["identity_closure"].is_null()
            || !p.plan.is_empty() && a["plan"] != "" && a["plan"] != p.plan
            || !live
                && !p.reset.is_some_and(|r| {
                    a["deadlines"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|d| d.as_i64().unwrap().abs_diff(r) <= 60)
                })
        {
            continue;
        }
        periods[id].members.push(i);
    }
    for a in &mut periods {
        let live = || {
            a.members
                .iter()
                .map(|&i| points[i])
                .filter(|p| p.sources & LIVE != 0)
        };
        if let Some(first) = live().next() {
            let last = live().next_back().unwrap();
            a.fields["observed_start"] = first.t.into();
            a.fields["observed_end"] = last.t.into();
            a.fields["meter_start"] = first.used.into();
            a.fields["meter_end"] = last.used.into();
            a.fields["saturated_at"] = json!(live().find(|p| p.used >= 100.).map(|p| p.t));
        }
    }
    periods
}

fn cost(prefix: &Prefix, start: f64, end: f64) -> (f64, i64) {
    // Reset economics owns [start,end), independently of the fit definition.
    let before = |t| {
        prefix
            .0
            .partition_point(|p| p.0 < t)
            .checked_sub(1)
            .map_or((0., 0), |i| (prefix.0[i].1, prefix.0[i].2))
    };
    let (a, m) = before(start);
    let (b, n) = before(end.max(start));
    (b - a, n - m)
}

pub fn value(
    periods: &mut [Bucket],
    windows: &[Value],
    prefix: &Prefix,
    complete: bool,
) -> Result<()> {
    for period in periods.iter_mut() {
        let a = &mut period.fields;
        let start = a["start"].as_f64().unwrap();
        let end = a["end"].as_f64().unwrap();
        let edge = |k: &str| {
            ["reset", "identity"]
                .iter()
                .find_map(|name| a[format!("{name}_{k}")]["earliest"].as_f64())
        };
        let end = if edge("closure").is_none() {
            end.next_up()
        } else {
            end
        };
        let (usd, n) = cost(prefix, start, end);
        let (lo, m) = cost(prefix, start, edge("closure").unwrap_or(end));
        let (hi, k) = cost(prefix, edge("opening").unwrap_or(start), end);
        let mut best = None;
        let mut rank = (f64::NEG_INFINITY, "");
        for &i in &period.fits {
            let w = &windows[i];
            if !windows::valid(w)
                || ["limit_id", "duration_minutes", "plan"]
                    .iter()
                    .any(|k| w[*k] != a[*k])
            {
                continue;
            }
            let t = seconds(micros(w["start"].as_str().unwrap())?);
            let last = w["end"].as_str().unwrap();
            if t < start || seconds(micros(last)?) > end {
                continue;
            }
            if let Some(full) = a["saturated_at"].as_f64()
                && (t >= full || seconds(micros(w["fit_end"].as_str().unwrap_or(last))?) > full)
            {
                continue;
            }
            let weight = (w["estimate"]["span"].as_f64().unwrap(), last);
            if weight > rank {
                rank = weight;
                best = Some(i)
            }
        }
        let map = a.as_object_mut().unwrap();
        map.extend(json!({
            "usage_usd":usd,"usage_usd_min":lo,"usage_usd_max":hi,
            "unpriced_tokens":n,"unpriced_tokens_min":m,"unpriced_tokens_max":k,
            "coverage_complete":complete,"allowance_used":map["meter_end"],"allowance_fit_index":best,
            "allowance_value":best.map(|i|&windows[i]["estimate"]["value"]),
            "allowance_confidence":best.map_or("insufficient",|i|windows[i]["estimate"]["confidence"].as_str().unwrap())
        }).as_object().unwrap().clone());
    }
    periods.sort_by(|a, b| {
        ["end", "start"]
            .into_iter()
            .map(|k| {
                b.fields[k]
                    .as_f64()
                    .unwrap()
                    .total_cmp(&a.fields[k].as_f64().unwrap())
            })
            .find(|c| !c.is_eq())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(())
}
