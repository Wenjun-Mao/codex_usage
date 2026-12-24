//! Sound accounting stays separate from measured language and image usage.
mod canonical;
mod render;

use crate::Filter;
use anyhow::{Context, Result};
use canonical::{Kind, Operation, Outcome};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashSet},
};

pub const AUDIO_PRICING_REVISION: &str = "sound-realtime-output-v1";

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Unknown,
    Pending,
    Partial,
    Complete,
}

fn coverage(db: &Connection) -> Result<Status> {
    #[derive(Deserialize)]
    struct Marker {
        status: String,
    }
    if !usage_ledger::audio::available(db)? || !db.table_exists(Some("main"), "ledger_meta")? {
        return Ok(Status::Unknown);
    }
    let marker: Option<String> = db
        .query_row(
            "SELECT value FROM main.ledger_meta WHERE key='audio_coverage_v1'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    // Derived structs also accept positional arrays. Only an explicit
    // object with a single unambiguous status attests coverage.
    let status = marker
        .filter(|v| v.trim_start().starts_with('{'))
        .and_then(|v| serde_json::from_str::<Marker>(&v).ok())
        .map(|m| m.status);
    Ok(match status.as_deref() {
        Some("pending") => Status::Pending,
        Some("partial") => Status::Partial,
        Some("complete") => Status::Complete,
        _ => Status::Unknown,
    })
}

#[derive(Default, Serialize)]
struct Estimate {
    output_count: u64,
    requested_ms: u64,
    output_tokens: u64,
    api_usd: f64,
    credits: f64,
}

impl Estimate {
    fn add(&mut self, ms: u64) {
        self.output_count += 1;
        // A subset of the checked requested_ms sum, in whole 100 ms steps.
        self.requested_ms += ms;
        self.output_tokens = self.requested_ms / 50;
        self.api_usd = self.output_tokens as f64 * 64.0 / 1_000_000.0;
        self.credits = self.output_tokens as f64 * (64.0 * 25.0) / 1_000_000.0;
    }
}

#[derive(Default, Serialize)]
struct Summary {
    operation_count: u64,
    generate_count: u64,
    extend_count: u64,
    attempted_count: u64,
    failed_count: u64,
    unverified_count: u64,
    succeeded_count: u64,
    output_count: u64,
    requested_ms: u64,
    requested_count: u64,
    elapsed_ms: u64,
    elapsed_count: u64,
    unpriced_output_count: u64,
    estimate: Option<Estimate>,
}

impl Summary {
    fn record(&mut self, op: &Operation) -> Result<()> {
        self.operation_count += 1;
        match op.kind {
            Kind::Generate => self.generate_count += 1,
            Kind::Extend => self.extend_count += 1,
            Kind::Lookup => unreachable!("lookup is not an audio submission"),
        }
        if let Some(ms) = op.elapsed_ms {
            self.elapsed_count += 1;
            self.elapsed_ms = self
                .elapsed_ms
                .checked_add(ms)
                .context("audio elapsed overflow")?;
        }
        match op.outcome {
            Outcome::Attempted => self.attempted_count += 1,
            Outcome::Failed => self.failed_count += 1,
            Outcome::Unverified => self.unverified_count += 1,
            Outcome::Succeeded => {
                self.succeeded_count += 1;
                self.output_count += 1;
                if let Some(ms) = op.requested_ms {
                    self.requested_count += 1;
                    self.requested_ms = self
                        .requested_ms
                        .checked_add(ms)
                        .context("audio request overflow")?;
                }
                if let Some(ms) = op.requested_ms.filter(|_| op.allow_estimate) {
                    self.estimate.get_or_insert_default().add(ms);
                } else {
                    self.unpriced_output_count += 1;
                }
            }
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct Group {
    project_key: String,
    label: String,
    summary: Summary,
}

/// Returns local HTML and an INTERNAL projection. Issue project handles in
/// place of local keys and labels before exporting, as for image activity.
pub fn audio(db: &Connection, filter: &Filter<'_>) -> Result<(String, Value)> {
    let status = coverage(db)?;
    let mut total = Summary::default();
    let mut groups = BTreeMap::new();
    if status != Status::Unknown {
        let selected: HashSet<_> = filter
            .projects
            .iter()
            .map(String::as_str)
            .filter(|k| !k.is_empty())
            .collect();
        canonical::visit(db, |op| {
            // Only the original submission owns the day and direct project.
            if filter.start_us.is_some_and(|t| op.timestamp_us < t)
                || filter.end_us.is_some_and(|t| op.timestamp_us >= t)
                || (!selected.is_empty() && !selected.contains(op.project.key.as_str()))
            {
                return Ok(());
            }
            let group = groups
                .entry(op.project.key.clone())
                .or_insert_with(|| Group {
                    project_key: op.project.key.clone(),
                    label: if op.project.label.is_empty() {
                        "Unassigned".into()
                    } else {
                        op.project.label.clone()
                    },
                    summary: Summary::default(),
                });
            total.record(op)?;
            group.summary.record(op)
        })?;
    }
    let mut projects: Vec<_> = groups.into_values().collect();
    projects.sort_by_cached_key(|g| (Reverse(g.summary.operation_count), g.label.to_lowercase()));
    let html = render::section(&total, &projects, status);
    let projection = json!({
        "coverage": {"status": status, "complete": status == Status::Complete},
        "summary": total,
        "projects": projects,
    });
    Ok((html, projection))
}
