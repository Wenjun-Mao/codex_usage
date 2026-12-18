//! Strict v1 allowlists: never serialize a storage snapshot directly.
use crate::contract::{Handles, named, scalar_fields};
use anyhow::{Context, Result};
use chrono::{SecondsFormat, Utc};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

const TREE:&str="root_bytes descendant_bytes descendant_count active_file_count archived_file_count
    active_bytes archived_bytes physical_file_count total_bytes share has_missing_root has_relationship_cycle
    duplicate_file_count is_large_root is_large_tree analyzed_bytes analysis_coverage compacted_record_count
    compacted_bytes compacted_share largest_compacted_record_bytes media_compacted_record_count
    embedded_media_occurrence_count large_descendant_file_count large_descendant_bytes
    large_descendant_share has_history_amplification has_media_amplification has_active_root_history_risk";

pub fn tree(home: &Path, handles: &Handles, v: &Value, id: &str) -> Result<Value> {
    let project = v["project_key"].as_str().context("missing tree project")?;
    let mut t = scalar_fields(v, TREE);
    let mut identity = named("Tree", id.to_owned());
    t["id"] = identity["id"].take();
    t["label"] = identity["label"].take();
    t["project_id"] = handles.issue(home, "project", project)?.into();
    t["analysis_status"] = match v["analysis_status"].as_str() {
        Some(s @ ("complete" | "partial" | "not_analyzed")) => s,
        _ => anyhow::bail!("unknown analysis status"),
    }
    .into();
    let mut codes = v["metadata_diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| {
            matches!(
                *s,
                "session_meta_unreadable"
                    | "session_meta_limit_exceeded"
                    | "session_meta_missing"
                    | "task_relationship_cycle"
            )
        })
        .collect::<BTreeSet<_>>();
    if t["has_relationship_cycle"] == true {
        codes.insert("task_relationship_cycle");
    }
    t["diagnostics"] = json!(codes);
    Ok(t)
}

pub fn envelope(snapshot: &Value, ids: &[&str]) -> Result<Value> {
    let mut totals = scalar_fields(
        &snapshot["totals"],
        "root_bytes descendant_bytes active_bytes
        archived_bytes physical_file_count task_tree_count",
    );
    totals["corpus_bytes"] = snapshot["totals"]["total_bytes"]
        .as_u64()
        .context("missing total")?
        .into();
    let mut roots = vec![];
    for root in snapshot["roots"]
        .as_array()
        .context("missing storage roots")?
    {
        let mut row = scalar_fields(root, "exists jsonl_count total_bytes");
        row["storage_state"] = match root["storage_state"].as_str() {
            Some(s @ ("active" | "archived")) => s,
            _ => anyhow::bail!("invalid root state"),
        }
        .into();
        roots.push(row)
    }
    Ok(
        json!({"schema_version":1,"observed_at":Utc::now().to_rfc3339_opts(SecondsFormat::Micros,false),
        "scope":{"project_ids":ids},"source":"bounded filesystem metadata",
        "totals":totals,"roots":roots}),
    )
}
