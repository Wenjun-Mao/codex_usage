use crate::{
    contract::{Handles, identifier, named, scalar_fields},
    language::{language, usage},
    snapshots::{Observation, Rows},
};
use anyhow::{Context, Result};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::Path;
use usage_metrics::Filter;
use usage_query::{Selection, Totals, categories};

pub const DIMENSIONS: [&str; 5] = ["project", "model", "agent", "day", "hour"];

pub fn projects(db: &Connection, home: &Path, handles: &Handles) -> Result<Rows> {
    let mut stmt = db.prepare("select project_key from ledger_projects order by project_key")?;
    let mut rows = Rows::default();
    for key in stmt.query_map([], |r| r.get::<_, String>(0))? {
        rows.add(
            "project",
            named("Project", handles.issue(home, "project", &key?)?),
        )?;
    }
    Ok(rows)
}

fn row(mut identity: Value, t: &Totals) -> Value {
    let mut data = language(t);
    data["id"] = identity["id"].take();
    data["label"] = identity["label"].take();
    data["categories"] = categories(t).into();
    data
}

pub fn materialize(
    db: &Connection,
    home: &Path,
    handles: &Handles,
    s: &Selection,
    envelope: Value,
) -> Result<Observation> {
    let prices = usage_account::price_book(db)?;
    let data = usage_query::summarize(db, s, &prices)?;
    let mut rows = Rows::default();
    for (key, p) in &data.projects {
        let mut r = row(
            named("Project", handles.issue(home, "project", key)?),
            &p.total,
        );
        r["economics"] = serde_json::to_value(&p.economics)?;
        rows.add("project", r)?;
    }
    for (key, m) in &data.all.models {
        let label = if identifier(key) {
            key.as_str()
        } else {
            "Unknown model"
        };
        rows.add(
            "model",
            row(
                json!({"id":handles.issue(home,"model",key)?,"label":label}),
                &m.total,
            ),
        )?;
    }
    for (key, a) in &data.agents {
        let mut r = row(named("Agent", handles.issue(home, "agent", key)?), &a.total);
        r["root_id"] = handles.issue(home, "agent", &a.root)?.into();
        r["role"] = a.role.into();
        r["active_days"] = a.days.len().into();
        rows.add("agent", r)?;
    }
    for (date, d) in &data.days {
        rows.add("day", row(json!({"id":date,"label":date}), &d.total))?;
        for (hour, t) in &d.hours {
            let key = format!("{date} {hour:02}:00");
            rows.add("hour", row(json!({"id":key,"label":key}), t))?;
        }
    }
    let roles: Vec<_> = data
        .agent_roles
        .iter()
        .map(|(role, t)| {
            json!({
                "role":role,"usage":usage(t),"responses":t.responses
            })
        })
        .collect();
    let counts: Value = DIMENSIONS
        .iter()
        .map(|&d| (d.to_owned(), Value::from(rows.count(d))))
        .collect();
    let mut summary = json!({"language":language(&data.all.total),"categories":categories(&data.all.total),
        "roles":roles,"economics":data.all.economics,"row_counts":counts});
    let filter = Filter {
        start_us: s.start_us,
        end_us: s.end_us,
        timezone: s.timezone,
        projects: &s.projects,
        transitions: s.transitions,
        theme: &s.theme,
        scope: "private-companion-v1",
    };
    let (_, images) = usage_metrics::images(db, &filter, &envelope["status"]["image_backfill"])?;
    add_images(&mut summary, &images, home, handles)?;
    Ok(Observation {
        envelope,
        summary,
        rows,
    })
}

fn image_counts(v: &Value) -> Value {
    let mut counts = scalar_fields(
        v,
        "operation_count output_count generate_count edit_reference_count
        unknown_kind_count attempted_count succeeded_count failed_count",
    );
    for k in ["api_usd", "credits"] {
        counts[k] = scalar_fields(
            &v[k],
            "exact_amount estimated_low estimated_high exact_operation_count
            estimated_operation_count unpriced_operation_count credit_equivalent_operation_count",
        );
    }
    counts
}

fn add_images(summary: &mut Value, images: &Value, home: &Path, handles: &Handles) -> Result<()> {
    summary["images"] = image_counts(&images["summary"]);
    summary["image_coverage"] = scalar_fields(
        &images["coverage"],
        "complete artifacts_total tasks_total tasks_completed tasks_unavailable",
    );
    let models = images["models"].as_array().context("missing models")?;
    let projects = images["projects"].as_array().context("missing projects")?;
    let mut p = vec![];
    for group in projects.iter().take(25) {
        let key = group["project_key"]
            .as_str()
            .context("missing project key")?;
        p.push(json!({"project_id":handles.issue(home,"project",key)?,
            "summary":image_counts(&group["summary"])}));
    }
    let m: Vec<_> = models
        .iter()
        .take(25)
        .map(|group| {
            let label = group["label"]
                .as_str()
                .filter(|l| {
                    matches!(
                        *l,
                        "GPT Image 2"
                            | "GPT Image 2.5"
                            | "GPT Image 2.5 Flare"
                            | "GPT Image 2.5 Sunburst"
                    )
                })
                .unwrap_or("Unresolved image model");
            json!({"label":label,"summary":image_counts(&group["summary"])})
        })
        .collect();
    summary["image_groups"] = json!({"models":m,"projects":p,
        "models_truncated":models.len()>25,"projects_truncated":projects.len()>25});
    Ok(())
}

pub fn compare(left: &Value, right: &Value) -> Value {
    let mut changes = json!({});
    for (metric, category, field) in [
        ("tokens", "usage", "total_tokens"),
        ("api_cost_usd", "api_cost", "total_usd"),
        (
            "estimated_standard_credits",
            "estimated_standard_credits",
            "total_credits",
        ),
    ] {
        let a = &left["language"][category][field];
        let b = &right["language"][category][field];
        let delta = match (a.as_i64(), b.as_i64()) {
            (Some(x), Some(y)) => Value::from(y - x),
            _ => Value::from(b.as_f64().unwrap() - a.as_f64().unwrap()),
        };
        let base = a.as_f64().unwrap();
        let percent = (base != 0.).then(|| 100. * delta.as_f64().unwrap() / base);
        changes[metric] = json!({"left":a,"right":b,"delta":delta,"percent_change":percent});
    }
    json!({"left":left,"right":right,"changes":changes,"direction":"right minus left"})
}
