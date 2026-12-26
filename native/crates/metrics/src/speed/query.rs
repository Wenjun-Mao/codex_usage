use super::calendar::{Hour, local};
use crate::Filter;
use anyhow::{Context, Result, ensure};
use chrono::NaiveDate;
use rusqlite::{Connection, params_from_iter};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use usage_query::{contexts, transitions};

pub(super) struct Stats {
    pub n: usize,
    pub tasks: usize,
    pub sources: usize,
    pub median: f64,
    pub p25: f64,
    pub p75: f64,
}
impl Stats {
    pub fn small(&self) -> bool {
        self.n < 20
    }
}

#[derive(Default)]
struct Samples {
    rates: Vec<f64>,
    tasks: HashSet<usize>,
    sources: HashSet<i64>,
}
impl Samples {
    fn push(&mut self, rate: f64, task: usize, source: i64) {
        self.rates.push(rate);
        self.tasks.insert(task);
        self.sources.insert(source);
    }
    fn describe(mut self) -> Option<Stats> {
        let n = self.rates.len();
        if n < 5 {
            return None;
        }
        self.rates.sort_unstable_by(f64::total_cmp);
        let v = self.rates;
        // Inclusive quartiles (statistics.quantiles(method="inclusive")).
        let quartile = |k: usize| {
            let j = (n - 1) * k;
            let i = j / 4;
            let delta = (j % 4) as f64;
            (v[i] * (4. - delta) + v[i + 1] * delta) / 4.
        };
        Some(Stats {
            n,
            tasks: self.tasks.len(),
            sources: self.sources.len(),
            median: if n % 2 == 1 {
                v[n / 2]
            } else {
                (v[n / 2 - 1] + v[n / 2]) / 2.
            },
            p25: quartile(1),
            p75: quartile(3),
        })
    }
}

#[derive(Default)]
struct Groups {
    all: Samples,
    daily: BTreeMap<NaiveDate, Samples>,
    hourly: BTreeMap<Hour, Samples>,
}
pub(super) struct Series {
    // The range summary reports 1-4 eligible samples even without a median.
    pub count: usize,
    pub summary: Option<Stats>,
    pub daily: BTreeMap<NaiveDate, Stats>,
    pub hourly: BTreeMap<Hour, Stats>,
}
fn eligible<K: Ord>(groups: BTreeMap<K, Samples>) -> BTreeMap<K, Stats> {
    groups
        .into_iter()
        .filter_map(|(k, s)| Some((k, s.describe()?)))
        .collect()
}
impl From<Groups> for Series {
    fn from(groups: Groups) -> Self {
        Self {
            count: groups.all.rates.len(),
            summary: groups.all.describe(),
            daily: eligible(groups.daily),
            hourly: eligible(groups.hourly),
        }
    }
}
pub(super) struct Data {
    pub models: Vec<(String, Series)>,
    pub reasons: BTreeMap<String, u64>,
}

#[derive(Deserialize)]
struct Fact {
    usage: [u64; 6],
    start_ms: f64,
    end_ms: f64,
    metric_version: Option<u32>,
    min_item_ms: Option<f64>,
}

pub(super) fn aggregate(db: &Connection, filter: &Filter) -> Result<Data> {
    let mut keys = filter
        .projects
        .iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    keys.sort();
    let rules = if keys.is_empty() || !filter.transitions {
        vec![]
    } else {
        transitions(db)?
    };
    let mut projects = HashMap::new();
    if !keys.is_empty() {
        for (id, p) in contexts(db)? {
            // A transition keeps the original project and aliases selectable.
            // Only previously unselected contexts need a temporal lookup.
            let moved = rules
                .iter()
                .rev()
                .filter(|r| r.source == p.key)
                .collect::<Vec<_>>();
            projects.insert(id, (p.selected(&keys), moved));
        }
    }
    let (bounds, args) = filter.bounds();
    let mut stmt = db.prepare_cached(&format!(
        "SELECT e.context_id,e.task_id,e.timestamp_us,g.source_id,m.model_key,
            CASE WHEN i.conflict THEN 'conflicting_response_identity'
                 WHEN f.reason<>'' THEN f.reason
                 WHEN i.generation_id IS NOT f.generation_id OR i.record_index IS NOT f.record_index
                     THEN 'equivalent_duplicate'
                 ELSE '' END, f.evidence_json
         FROM ledger_speed_facts f JOIN ledger_generations g USING(generation_id)
         JOIN ledger_usage_events e ON e.generation_id=f.generation_id AND e.source_record_index=f.record_index
         JOIN ledger_models m ON m.model_id=e.model_id
         LEFT JOIN ledger_speed_identities i ON i.response_id=f.response_id
         WHERE g.status='trusted'{bounds}"
    ))?;
    let mut rows = stmt.query(params_from_iter(args))?;
    let mut models = BTreeMap::<String, Groups>::new();
    let mut reasons = BTreeMap::new();
    let mut tasks = HashMap::<String, usize>::new();
    while let Some(row) = rows.next()? {
        let task = row.get_ref(1)?.as_str()?;
        let stamp = row.get(2)?;
        if !keys.is_empty() {
            let (selected, moved) = projects
                .get(&row.get::<_, i64>(0)?)
                .context("missing speed project")?;
            if !selected
                && !moved
                    .iter()
                    .find(|r| {
                        stamp >= r.at_us
                            && (r.tasks.is_empty() || r.tasks.iter().any(|t| t == task))
                    })
                    .is_some_and(|r| r.target.selected(&keys))
            {
                continue;
            }
        }
        let reason = row.get_ref(5)?.as_str()?;
        if !reason.is_empty() {
            *reasons.entry(reason.to_string()).or_default() += 1;
            continue;
        }
        let fact: Fact =
            serde_json::from_str(row.get_ref(6)?.as_str()?).context("invalid speed evidence")?;
        ensure!(
            fact.metric_version.unwrap_or(1) == 1,
            "unsupported timing metric"
        );
        let output = fact.usage[3];
        let elapsed = fact.end_ms - fact.start_ms;
        if output < 500 {
            *reasons.entry("short_response".into()).or_default() += 1;
            continue;
        }
        if !elapsed.is_finite() || elapsed < 10. || fact.min_item_ms.is_some_and(|ms| ms < 10.) {
            *reasons.entry("invalid_timing".into()).or_default() += 1;
            continue;
        }
        let rate = output as f64 * 1000. / elapsed;
        let t = local(stamp, filter.timezone)?;
        let source = row.get(3)?;
        let id = tasks.get(task).copied().unwrap_or_else(|| {
            let next = tasks.len();
            tasks.insert(task.to_owned(), next);
            next
        });
        let model = row.get_ref(4)?.as_str()?;
        if !models.contains_key(model) {
            models.insert(model.to_owned(), Groups::default());
        }
        let group = models.get_mut(model).unwrap();
        group.all.push(rate, id, source);
        group
            .daily
            .entry(t.date_naive())
            .or_default()
            .push(rate, id, source);
        group
            .hourly
            .entry(t.into())
            .or_default()
            .push(rate, id, source);
    }
    let mut models = models
        .into_iter()
        .map(|(k, v)| (k, Series::from(v)))
        .collect::<Vec<_>>();
    models.sort_by_cached_key(|(name, _)| usage_view::model_order(name));
    Ok(Data { models, reasons })
}
