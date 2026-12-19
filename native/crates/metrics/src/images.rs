mod estimate;
mod pricing;
mod render;
use crate::Filter;
use anyhow::{Context, Result, bail};
use estimate::Estimate;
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
    fn record(&mut self, value: Option<f64>, equivalent: bool, scenario: Option<f64>) {
        match (value, scenario) {
            (None, Some(v)) => {
                self.estimated_operation_count += 1;
                self.estimated_low += v;
                self.estimated_high += v;
            }
            (None, None) => self.unpriced_operation_count += 1,
            (Some(v), _) if equivalent => {
                self.estimated_operation_count += 1;
                self.credit_equivalent_operation_count += 1;
                self.estimated_low += v;
                self.estimated_high += v;
            }
            (Some(v), _) => {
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
    #[serde(skip_serializing_if = "Option::is_none")]
    estimate: Option<Estimate>,
}
impl Summary {
    fn record(
        &mut self,
        kind: &str,
        outcome: &str,
        outputs: u64,
        value: &pricing::Valuation,
        estimate: Option<&Estimate>,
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
        self.api_usd
            .record(value.api, false, estimate.map(|e| e.api_usd));
        self.credits
            .record(value.credits, value.equivalent, estimate.map(|e| e.credits));
        if let Some(e) = estimate {
            self.estimate.get_or_insert_default().add(e)?;
        }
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
                f.evidence_json,f.usage_json,f.output_width,f.output_height,f.quality
         FROM ({}) f
         JOIN ledger_projects p USING(project_id)
         WHERE 1{bounds}
         ORDER BY f.timestamp_us,f.image_event_id",
        usage_ledger::TRUSTED_IMAGES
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
        // Older writers synthesized a filename even for failed extensions.
        let outputs = if outcome == "succeeded" {
            u64::try_from(row.get::<_, i64>(5)?)?
        } else {
            0
        };
        let estimate = if value.allow_scenario && value.api.is_none() && outcome == "succeeded" {
            let side = |col: usize| {
                row.get::<_, Option<i64>>(col)
                    .map(|n| n.and_then(|x| u32::try_from(x).ok()))
            };
            Estimate::new(
                outputs,
                side(8)?.zip(side(9)?),
                row.get_ref(10)?.as_str()?,
                &usage,
            )
        } else {
            None
        };
        for summary in [&mut total, by_model, by_project] {
            summary.record(kind, outcome, outputs, &value, estimate.as_ref())?;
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
