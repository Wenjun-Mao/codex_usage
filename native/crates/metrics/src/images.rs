mod pricing;
mod render;
use crate::Filter;
use anyhow::{Context, Result, bail};
pub use pricing::IMAGE_PRICING_REVISION;
use rusqlite::{Connection, params_from_iter};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashSet},
};

#[derive(Default, Serialize)]
struct Money {
    exact_amount: f64,
    estimated_low: f64,
    estimated_high: f64,
    exact_operation_count: u64,
    estimated_operation_count: u64,
    unpriced_operation_count: u64,
    credit_equivalent_operation_count: u64,
}
impl Money {
    fn record(&mut self, value: Option<f64>, equivalent: bool) {
        match value {
            None => self.unpriced_operation_count += 1,
            Some(v) if equivalent => {
                self.estimated_operation_count += 1;
                self.credit_equivalent_operation_count += 1;
                self.estimated_low += v;
                self.estimated_high += v;
            }
            Some(v) => {
                self.exact_operation_count += 1;
                self.exact_amount += v;
            }
        }
    }
}

#[derive(Default, Serialize)]
struct Summary {
    operation_count: u64,
    output_count: u64,
    generate_count: u64,
    edit_reference_count: u64,
    unknown_kind_count: u64,
    attempted_count: u64,
    succeeded_count: u64,
    failed_count: u64,
    api_usd: Money,
    credits: Money,
}
impl Summary {
    fn record(
        &mut self,
        kind: &str,
        outcome: &str,
        outputs: u64,
        value: &pricing::Valuation,
    ) -> Result<()> {
        self.operation_count += 1;
        self.output_count = self
            .output_count
            .checked_add(outputs)
            .context("image output count overflow")?;
        match kind {
            "generate" => self.generate_count += 1,
            "edit_reference" => self.edit_reference_count += 1,
            "unknown" => self.unknown_kind_count += 1,
            _ => bail!("invalid image operation"),
        }
        match outcome {
            "attempted" => self.attempted_count += 1,
            "succeeded" => self.succeeded_count += 1,
            "failed" => self.failed_count += 1,
            _ => bail!("invalid image outcome"),
        }
        self.api_usd.record(value.api, false);
        self.credits.record(value.credits, value.equivalent);
        Ok(())
    }
}

#[derive(Serialize)]
struct Group {
    #[serde(skip_serializing_if = "Option::is_none")]
    project_key: Option<String>,
    label: String,
    summary: Summary,
}

#[derive(Serialize)]
struct Coverage {
    complete: bool,
    artifacts_total: u64,
    tasks_total: u64,
    tasks_completed: u64,
    tasks_unavailable: u64,
}

impl From<&Value> for Coverage {
    fn from(v: &Value) -> Self {
        let get = |k: &str| v[k].as_u64().unwrap_or(0);
        Self {
            complete: v["complete"].as_bool().unwrap_or(false),
            artifacts_total: get("artifacts_total"),
            tasks_total: get("tasks_total"),
            tasks_completed: get("tasks_completed"),
            tasks_unavailable: get("tasks_unavailable"),
        }
    }
}

/// Returns local HTML and an INTERNAL companion projection. Before export,
/// replace each project's key and label with an issued project_id handle.
pub fn images(db: &Connection, filter: &Filter, coverage: &Value) -> Result<(String, Value)> {
    let coverage = Coverage::from(coverage);
    let selected: HashSet<_> = filter
        .projects
        .iter()
        .map(String::as_str)
        .filter(|k| !k.is_empty())
        .collect();
    let (bounds, args) = filter.bounds();
    let mut stmt = db.prepare_cached(&format!(
        "SELECT p.project_key,p.label,f.timestamp_us,f.kind,f.outcome,f.output_count,
                f.evidence_json,f.usage_json
         FROM ledger_image_events f JOIN ledger_generations g USING(generation_id)
         JOIN ledger_projects p USING(project_id)
         WHERE g.status='trusted'{bounds}
         ORDER BY f.timestamp_us,f.image_event_id"
    ))?;
    let mut rows = stmt.query(params_from_iter(args))?;
    let mut total = Summary::default();
    let mut models = BTreeMap::new();
    let mut projects = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let key = row.get_ref(0)?.as_str()?;
        // Image facts already carry their verified project, without aliases
        // or the language-only temporal rewrites.
        if !selected.is_empty() && !selected.contains(key) {
            continue;
        }
        let evidence = row.get_ref(6)?.as_str()?;
        let evidence: Vec<Value> = if evidence.is_empty() {
            vec![]
        } else {
            serde_json::from_str(evidence)?
        };
        let usage = row.get_ref(7)?.as_str()?;
        let usage = if usage.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(usage)?
        };
        let value = pricing::value(row.get(2)?, &evidence, &usage);
        let by_model = models.entry(value.label).or_default();
        let by_project = projects
            .entry((key.to_owned(), row.get::<_, String>(1)?))
            .or_default();
        let kind = row.get_ref(3)?.as_str()?;
        let outcome = row.get_ref(4)?.as_str()?;
        let outputs = u64::try_from(row.get::<_, i64>(5)?)?;
        for summary in [&mut total, by_model, by_project] {
            summary.record(kind, outcome, outputs, &value)?;
        }
    }
    let mut models: Vec<_> = models
        .into_iter()
        .map(|(label, summary)| Group {
            project_key: None,
            label: label.into(),
            summary,
        })
        .collect();
    models.sort_by_key(|g| Reverse(g.summary.operation_count));
    let mut projects: Vec<_> = projects
        .into_iter()
        .map(|((key, label), summary)| Group {
            project_key: Some(key),
            label,
            summary,
        })
        .collect();
    projects.sort_by_cached_key(|g| (Reverse(g.summary.operation_count), g.label.to_lowercase()));
    for p in &mut projects {
        if p.label.is_empty() {
            p.label = "Unassigned".into();
        }
    }
    let html = render::section(&total, &models, &projects, &coverage);
    let projection =
        json!({"summary":total,"coverage":coverage,"models":models,"projects":projects});
    Ok((html, projection))
}
