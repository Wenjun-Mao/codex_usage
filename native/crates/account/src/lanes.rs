//! Preserve captures which cannot be assigned to a primary reset. Match the
//! authoritative, pre-authority and disputed timelines before filtering them.
use crate::continuity::{Continuity, Group};
use crate::history::Bucket;
use crate::quota::{Key, LIVE, Point};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value, json};
use std::collections::BTreeSet;

type Identity<'a> = (&'a str, bool);
type Lane = FxHashMap<Option<i64>, (usize, Continuity, Option<f64>)>;

fn identities<'a>(p: &[&'a Point], groups: &[&[usize]]) -> Vec<Identity<'a>> {
    let mut labels = Vec::with_capacity(groups.len());
    for &indexes in groups {
        let mut plan = "";
        let mut ambiguous = false;
        for &i in indexes {
            let next = p[i].plan.as_str();
            if next.is_empty() {
                continue;
            }
            if !plan.is_empty() && plan != next {
                ambiguous = true;
                plan = "";
                break;
            }
            plan = next;
        }
        labels.push((plan, ambiguous));
    }
    let mut prev = "";
    let mut i = 0;
    while i < labels.len() {
        if !labels[i].0.is_empty() {
            prev = labels[i].0;
            i += 1;
            continue;
        }
        let mut end = i;
        let mut conflict = false;
        while end < labels.len() && labels[end].0.is_empty() {
            conflict |= labels[end].1;
            end += 1
        }
        let next = labels.get(end).map_or("", |l| l.0);
        conflict |= !prev.is_empty() && !next.is_empty() && prev != next;
        let chosen = if conflict {
            ""
        } else if prev.is_empty() {
            next
        } else {
            prev
        };
        labels[i..end].fill((chosen, conflict));
        prev = next;
        i = end;
    }
    labels
}

struct Series<'a> {
    active: Lane,
    tainted: FxHashSet<Option<i64>>,
    known: &'a str,
    previous: Option<Identity<'a>>,
}

impl<'a> Series<'a> {
    fn transition(&mut self, id: Identity<'a>, buckets: &mut [Bucket]) -> &'static str {
        let plan = !self.known.is_empty() && !id.0.is_empty() && self.known != id.0;
        let boundary = self.previous.is_some_and(|p| p != id);
        let reason = if plan {
            "plan change"
        } else if boundary {
            "ambiguous plan metadata"
        } else {
            "left censored"
        };
        if boundary {
            for (duration, (index, _, _)) in self.active.drain() {
                let f = &mut buckets[index].fields;
                f["ended_by"] = reason.into();
                if id.1 || f["uncertain"] == true {
                    self.tainted.insert(duration);
                }
            }
        }
        if plan {
            self.tainted.clear()
        }
        if !id.0.is_empty() {
            self.known = id.0
        }
        self.previous = Some(id);
        reason
    }

    fn push(&mut self, g: Group, label: &str, buckets: &mut Vec<Bucket>) -> usize {
        let p = g.point;
        let dur = p.dur;
        let (slot, continuity, seen) = self
            .active
            .entry(dur)
            .or_insert_with(|| (usize::MAX, Continuity::default(), None));
        let old = continuity.reset.map(|(r, _)| r);
        let credit = continuity
            .credits
            .zip(g.credits)
            .is_some_and(|(a, b)| b < a);
        let reason = if g.conflict {
            *continuity = Continuity::default();
            "observation conflict"
        } else {
            continuity.push(&g)
        };
        let supported = matches!(reason, "scheduled reset" | "reset credit decrease");
        let skipped = reason == "scheduled reset"
            && dur.is_none_or(|d| g.reset.unwrap() - old.unwrap() > d * 60 + 60);
        if supported {
            self.tainted.remove(&dur);
        }
        if *slot == usize::MAX || !reason.is_empty() {
            let edge = if supported && credit && seen.is_some() {
                json!({"kind":reason,"earliest":*seen,"latest":p.t})
            } else if reason == "scheduled reset" {
                json!({"kind":reason,"earliest":old,"latest":old})
            } else {
                Value::Null
            };
            let (plan, ambiguous) = self.previous.unwrap();
            let mut uncertain = self.tainted.contains(&dur)
                || ambiguous
                || g.conflict
                || !reason.is_empty() && !supported;
            if *slot != usize::MAX {
                let old = &mut buckets[*slot].fields;
                old["ended_by"] = reason.into();
                old["reset_closure"] = edge.clone();
                uncertain |= old["uncertain"] == true && !supported;
            }
            *slot = buckets.len();
            buckets.push(Bucket::new(json!({
                "limit_id":p.limit,"duration_minutes":dur,"plan":plan,
                "boundary":if reason.is_empty(){label}else{reason},
                "uncertain":uncertain,"ended_by":"","current":false,"next_reset":null,
                "reset_opening":(!skipped).then_some(edge),"reset_closure":null
            })));
        }
        if !reason.is_empty() {
            *seen = None
        }
        if !g.conflict && g.credits.is_some() {
            *seen = Some(p.t)
        }
        let reset = continuity.reset.map(|r| r.0).filter(|&r| r as f64 > p.t);
        buckets[*slot].fields["next_reset"] = json!(reset);
        *slot
    }
}

fn segment(p: &[&Point], ids: Vec<usize>, owners: &mut [usize], buckets: &mut Vec<Bucket>) {
    let mut limits: FxHashMap<&str, Vec<usize>> = FxHashMap::default();
    for i in ids {
        limits.entry(&p[i].limit).or_default().push(i)
    }
    for (_, items) in limits {
        let groups: Vec<_> = items.chunk_by(|&a, &b| p[a].t == p[b].t).collect();
        let labels = identities(p, &groups);
        let mut lane = Series {
            active: Lane::default(),
            tainted: FxHashSet::default(),
            known: "",
            previous: None,
        };
        let mut durations: FxHashMap<Option<i64>, Vec<usize>> = FxHashMap::default();
        let mut members = Vec::new();
        for (indexes, id) in groups.into_iter().zip(labels) {
            let reason = lane.transition(id, buckets);
            if let &[i] = indexes {
                let owner = lane.push(Group::from(&[p[i]]), reason, buckets);
                buckets[owner].members.push(i);
                owners[i] = owner;
                continue;
            }
            for &i in indexes {
                durations.entry(p[i].dur).or_default().push(i)
            }
            for ids in durations.values_mut().filter(|v| !v.is_empty()) {
                members.clear();
                members.extend(ids.iter().map(|&i| p[i]));
                let owner = lane.push(Group::from(&members), reason, buckets);
                for i in ids.drain(..) {
                    buckets[owner].members.push(i);
                    owners[i] = owner;
                }
            }
        }
    }
}

fn disputed(p: &Point, a: &Point, b: &Point, owner: &Value) -> &'static str {
    if owner["uncertain"] == true {
        return "official range boundary uncertain";
    }
    if !p.plan.is_empty() && owner["plan"] != p.plan {
        return "task plan conflicts with official range";
    }
    if p.used < a.used.min(b.used) || p.used > a.used.max(b.used) {
        return "task meter outside bracketing official readings";
    }
    if p.reset.is_some() && a.reset.is_none() && b.reset.is_none() {
        return "task deadline not corroborated by official readings";
    }
    if p.credits.is_some() && a.credits.is_none() && b.credits.is_none() {
        return "task reset credits not corroborated by official readings";
    }
    for x in [a, b] {
        if p.reset
            .zip(x.reset)
            .is_some_and(|(a, b)| a.abs_diff(b) > 60)
        {
            return "task deadline conflicts with official range";
        }
        if p.credits.zip(x.credits).is_some_and(|(a, b)| a != b) {
            return "task reset credits conflict with official range";
        }
    }
    ""
}

pub fn unowned(p: &[&Point], anchors: &[Point], retain: impl Fn(usize) -> bool) -> Vec<Bucket> {
    let mut owners = vec![usize::MAX; p.len()];
    let mut buckets = Vec::new();
    let mut readings: FxHashMap<Key, Vec<usize>> = FxHashMap::default();
    let mut official = Vec::new();
    for (i, point) in p.iter().enumerate().filter(|(_, x)| x.sources & LIVE != 0) {
        readings.entry(point.key()).or_default().push(i);
        official.push(i)
    }
    segment(p, official, &mut owners, &mut buckets);
    let mut historical = Vec::new();
    let mut conflicts = Vec::new();
    let mut reasons = vec![""; p.len()];
    for (i, &point) in p.iter().enumerate().filter(|(_, x)| x.sources & LIVE == 0) {
        let Some(live) = readings.get(&point.key()).filter(|s| p[s[0]].t <= point.t) else {
            historical.push(i);
            continue;
        };
        let pos = live.partition_point(|&i| p[i].t <= point.t);
        let a = live[pos - 1];
        let b = if p[a].t == point.t {
            live[live.partition_point(|&i| p[i].t < point.t)]
        } else if pos == live.len() {
            conflicts.push(i);
            reasons[i] = "task reading outside official observed coverage";
            continue;
        } else {
            live[pos]
        };
        let id = owners[a];
        let why = if id != owners[b] {
            "task reading between distinct official ranges"
        } else {
            disputed(point, p[a], p[b], &buckets[id].fields)
        };
        if why.is_empty() {
            buckets[id].members.push(i);
            owners[i] = id;
        } else {
            conflicts.push(i);
            reasons[i] = why
        }
    }
    segment(p, historical, &mut owners, &mut buckets);
    let start = buckets.len();
    segment(p, conflicts, &mut owners, &mut buckets);
    for b in &mut buckets[start..] {
        b.fields["evidence_reasons"] = json!(
            b.members
                .iter()
                .map(|&i| reasons[i])
                .collect::<BTreeSet<_>>()
        );
    }
    // The display directory resolves authoritative deadlines before removing
    // captures owned by the reset directory.
    let mut current = FxHashMap::<usize, Option<i64>>::default();
    for anchor in anchors {
        let first = p.partition_point(|x| x.t < anchor.t);
        for i in first..p.len() {
            if p[i].t != anchor.t {
                break;
            }
            if p[i].same(anchor) {
                let deadline = anchor.reset.filter(|&x| x as f64 > anchor.t);
                let saved = current.entry(owners[i]).or_insert(deadline);
                if *saved != deadline {
                    *saved = None;
                }
                break;
            }
        }
    }
    for (id, deadline) in current {
        buckets[id].fields["next_reset"] = json!(deadline);
    }
    for b in &mut buckets {
        b.members.retain(|&i| retain(i));
        b.members.sort_unstable();
        b.fields["uncertain"] = true.into();
        // Reset diagnostics never confer current authority.
        b.fields["current"] = false.into();
    }
    buckets.retain(|b| !b.members.is_empty());
    buckets.sort_by_key(|b| std::cmp::Reverse(*b.members.last().unwrap()));
    buckets
}
