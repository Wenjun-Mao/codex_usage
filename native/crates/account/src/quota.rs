//! Preserve raw occurrences and a second, deduplicated calibration view.
//! Meter evidence sorts by instant; reset segmentation sorts by printed time.
use crate::calendar::{micros, seconds};
use crate::db::{Db, Row};
use anyhow::{Result, ensure};
use flate2::read::ZlibDecoder;
use rustc_hash::FxHashMap;
use serde_json::{Value, json};
use std::{io::Read, ops::Deref, sync::Arc};

pub const LIVE: u8 = 1;
const HISTORICAL: u8 = 2;
const PARSED: u8 = 4;
const UNKNOWN: u8 = 8;
pub const WEEK: i64 = 10080;
pub const FIELDS: &str = "o.timestamp,o.limit_id,o.slot,o.plan,o.used_percent,
                         o.duration_minutes,o.resets_at,o.reset_credits";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Labels {
    pub limit: String,
    pub slot: String,
    pub plan: String,
}

#[derive(Debug, Clone)]
pub struct Point {
    pub stamp: String,
    pub t: f64,
    pub names: Arc<Labels>,
    pub used: f64,
    pub dur: Option<i64>,
    pub reset: Option<i64>,
    pub credits: Option<i64>,
    pub sources: u8,
}

impl Deref for Point {
    type Target = Labels;
    fn deref(&self) -> &Labels {
        &self.names
    }
}

pub type Key<'a> = (&'a str, Option<i64>);
type Names = FxHashMap<(String, String, String), Arc<Labels>>;

impl Point {
    pub fn from_row(row: &Row, names: &mut Names, sources: u8) -> Result<Self> {
        let key = (
            row.text(1)?.to_owned(),
            row.text(2)?.to_owned(),
            row.text(3)?.to_owned(),
        );
        let names = names
            .entry(key)
            .or_insert_with_key(|(a, b, c)| {
                Arc::new(Labels {
                    limit: a.clone(),
                    slot: b.clone(),
                    plan: c.clone(),
                })
            })
            .clone();
        let stamp = row.text(0)?;
        let used = row.float(4)?;
        ensure!((0.0..=100.0).contains(&used), "invalid meter");
        Ok(Self {
            stamp: stamp.into(),
            t: seconds(micros(stamp)?),
            names,
            used,
            dur: row.optional(5)?,
            reset: row.optional(6)?,
            credits: row.optional(7)?,
            sources,
        })
    }
    pub fn key(&self) -> Key<'_> {
        (&self.limit, self.dur)
    }

    pub fn same(&self, other: &Point) -> bool {
        self.stamp == other.stamp
            && self.names == other.names
            && self.dur == other.dur
            && self.used == other.used
            && self.reset == other.reset
            && self.credits == other.credits
    }

    pub fn values(&self) -> Value {
        json!({"timestamp":self.stamp,"limit_id":self.limit,"slot":self.slot,"plan":self.plan,
            "duration_minutes":self.dur,"used_percent":self.used,
            "resets_at":self.reset,"reset_credits":self.credits})
    }

    pub fn exported(&self) -> Value {
        let mut value = self.values();
        value["provenance"] = Value::String(label(self.sources));
        value
    }
}

pub fn label(mask: u8) -> String {
    [
        (LIVE, "Live probe"),
        (HISTORICAL, "Recovered task snapshot"),
        (PARSED, "Task snapshot"),
        (UNKNOWN, "Unknown source"),
    ]
    .into_iter()
    .filter_map(|(flag, s)| (mask & flag != 0).then_some(s))
    .collect::<Vec<_>>()
    .join(", ")
}

pub struct Raw {
    pub points: Vec<Point>,
    pub by_time: Vec<usize>,
    pub(crate) distinct: Vec<usize>,
}

fn origin(name: &str) -> u8 {
    match name {
        "live" => LIVE,
        "parsed" => PARSED,
        "recovered" => HISTORICAL,
        _ => UNKNOWN,
    }
}

impl Raw {
    pub fn load(db: &Db, after: Option<i64>) -> Result<Self> {
        #[cfg(feature = "work-counters")]
        crate::work::record(|c| c.history_loads += 1);
        let mut points = Vec::new();
        let mut names = Names::default();
        let mut labels: FxHashMap<Box<str>, u8> = FxHashMap::default();
        let read = after.map_or(String::new(), |id| format!("where o.rowid>{id}"));
        // One scan and an exact-key join instead of a separate indexed
        // subquery per observation. On appends start at the new rowid.
        let lookup = if after.is_some() {
            format!(
                "select p.observation_key,p.provenance from quota_observations o
                cross join quota_provenance p using(observation_key) {read}"
            )
        } else {
            "select p.observation_key,p.provenance from quota_provenance p not indexed".to_owned()
        };
        db.each(&lookup, |r| {
            let key = r.text(0)?;
            let flag = origin(r.text(1)?);
            if let Some(mask) = labels.get_mut(key) {
                *mask |= flag;
            } else {
                labels.insert(key.into(), flag);
            }
            Ok(())
        })?;
        db.each(
            &format!(
                "select {FIELDS},o.timestamps_blob,o.observation_key
              from quota_observations o {read} order by o.timestamp,o.rowid"
            ),
            |row| {
                let sources = labels.get(row.text(9)?).copied().unwrap_or(UNKNOWN);
                let p = Point::from_row(&row, &mut names, sources)?;
                if let Some(blob) = row.blob(8)?.filter(|b| !b.is_empty()) {
                    let mut buf = Vec::new();
                    let limit = 64 * 1024 * 1024;
                    ZlibDecoder::new(blob).take(limit).read_to_end(&mut buf)?;
                    ensure!(buf.len() < limit as usize, "oversized quota expansion");
                    let stamps: Vec<String> = serde_json::from_slice(&buf)?;
                    ensure!(!stamps.is_empty(), "empty recovered timestamp group");
                    for stamp in stamps {
                        points.push(Point {
                            t: seconds(micros(&stamp)?),
                            stamp,
                            ..p.clone()
                        });
                    }
                } else {
                    points.push(p);
                }
                Ok(())
            },
        )?;
        drop(labels);
        Ok(Self::index(points))
    }

    pub fn extend(&mut self, mut new: Self) -> bool {
        let n = self.points.len();
        if let Some((&last, &first)) = self.by_time.last().zip(new.by_time.first())
            && self.points[last].t >= new.points[first].t
        {
            return false;
        }
        // Never force a history-sized relocation for each single-row append.
        fn grow<T>(data: &mut Vec<T>, additional: usize) {
            if data.capacity() - data.len() < additional {
                data.reserve_exact(additional.max(4096));
            }
        }
        grow(&mut self.points, new.points.len());
        grow(&mut self.by_time, new.by_time.len());
        grow(&mut self.distinct, new.distinct.len());
        self.points.append(&mut new.points);
        self.by_time.extend(new.by_time.into_iter().map(|i| i + n));
        self.distinct
            .extend(new.distinct.into_iter().map(|i| i + n));
        true
    }

    fn index(mut points: Vec<Point>) -> Self {
        let mut by_time: Vec<_> = (0..points.len()).collect();
        by_time.sort_by(|&a, &b| points[a].t.total_cmp(&points[b].t));
        let mut distinct: Vec<usize> = Vec::with_capacity(points.len());
        // Equal identities can only occur in the same instant. Merge their
        // labels but preserve the SQL position of every occurrence.
        let mut pos = 0;
        while pos < by_time.len() {
            let mut end = pos + 1;
            while end < by_time.len() && points[by_time[pos]].t == points[by_time[end]].t {
                end += 1;
            }
            let run = &by_time[pos..end];
            pos = end;
            let start = distinct.len();
            for &id in run {
                if let Some(&same) = distinct[start..]
                    .iter()
                    .find(|&&j| points[id].same(&points[j]))
                {
                    points[same].sources |= points[id].sources;
                } else {
                    distinct.push(id);
                }
            }
            if distinct.len() - start != run.len() {
                for &id in run {
                    let same = distinct[start..]
                        .iter()
                        .find(|&&j| points[id].same(&points[j]))
                        .unwrap();
                    points[id].sources = points[*same].sources;
                }
            }
        }
        Self {
            points,
            by_time,
            distinct,
        }
    }

    pub fn calibration(&self) -> Vec<&Point> {
        let mut latest: FxHashMap<Key, (f64, Option<&Point>)> = FxHashMap::default();
        let mut fit = Vec::with_capacity(self.distinct.len());
        for run in self
            .distinct
            .chunk_by(|&a, &b| self.points[a].t == self.points[b].t)
        {
            let first = fit.len();
            for p in run
                .iter()
                .map(|&id| &self.points[id])
                .filter(|p| p.sources & LIVE != 0 && p.dur.is_some())
            {
                let slot = latest.entry(p.key()).or_insert((p.t, Some(p)));
                if slot.0 != p.t {
                    *slot = (p.t, Some(p));
                } else if let Some(old) = slot.1
                    && (old.plan != p.plan
                        || old.reset != p.reset
                        || old.credits != p.credits
                        || old.used != p.used)
                {
                    slot.1 = None;
                }
            }
            for &id in run {
                let p = &self.points[id];
                if p.sources & LIVE == 0
                    && p.sources & (HISTORICAL | PARSED) != 0
                    && let Some((_, Some(a))) = latest.get(&p.key())
                    && p.t > a.t
                    && p.t - a.t <= 1800.
                    && !a.plan.is_empty()
                    && a.plan == p.plan
                    && a.reset == p.reset
                    && a.reset.is_some_and(|r| p.t < r as f64)
                    && a.credits.is_some()
                    && (p.credits.is_none() || p.credits == a.credits)
                    && a.used - p.used >= 5.
                {
                    continue;
                }
                fit.push(p);
            }
            // The stable sorting of raw occurrences already preserved SQL
            // order, including the first occurrence of merged identities.
            fit[first..].sort_by(|a, b| a.slot.cmp(&b.slot));
        }
        fit
    }
}
