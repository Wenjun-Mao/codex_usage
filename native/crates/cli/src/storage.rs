use crate::{Request, args::Storage, diagnostics::Timing, print_json, terminal};
use anyhow::{Context, Result};
use serde_json::Value;
use std::io::Write;
use usage_view::number;

pub fn run(
    action: &Storage,
    request: &Request,
    timing: &mut Timing,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<()> {
    let home = &request.fixture.home;
    match action {
        Storage::Snapshot { json, .. } => {
            let payload = usage_storage::snapshot(home, request.projects())?;
            timing.mark("storage_refresh");
            if *json {
                print_json(out, payload)
            } else {
                snapshot(&payload, out)
            }
        }
        Storage::Analyze {
            tree_id,
            json,
            progress_json,
        } => {
            let mut status = Ok(());
            let payload = usage_storage::analyze_with_progress(home, tree_id, |v| {
                if *progress_json && status.is_ok() {
                    status = writeln!(err, "{v}").and_then(|_| err.flush());
                }
            })?;
            status?;
            if *json {
                return print_json(out, payload);
            }
            let data = &payload["analysis"];
            writeln!(
                out,
                "Analyzed {} of {} files | read {} bytes | tree {}",
                number(
                    data["files_analyzed"]
                        .as_u64()
                        .context("missing analyzed count")?
                ),
                number(
                    data["files_total"]
                        .as_u64()
                        .context("missing total count")?
                ),
                number(
                    data["source_bytes_read"]
                        .as_u64()
                        .context("missing byte count")?
                ),
                terminal(tree_id)
            )?;
            Ok(())
        }
    }
}

fn bytes(v: &Value) -> String {
    format_bytes(v.as_u64().unwrap_or_default())
}

pub(crate) fn format_bytes(n: u64) -> String {
    if n < 1024 {
        return format!("{} B", number(n));
    }
    let mut size = n as f64;
    for unit in ["KiB", "MiB", "GiB", "TiB", "PiB"] {
        size /= 1024.;
        if size < 1024. || unit == "PiB" {
            return format!("{size:.2} {unit}");
        }
    }
    unreachable!()
}

fn flags(tree: &Value) -> String {
    let mut flags = Vec::new();
    for (k, label) in [
        ("is_large_root", "high inherited root"),
        ("is_large_tree", "large task tree"),
        ("has_history_amplification", "history amplification"),
        ("has_media_amplification", "inline media amplification"),
        ("has_active_root_history_risk", "active root history risk"),
    ] {
        if tree[k] == true {
            flags.push(label.into());
        }
    }
    if tree["analysis_status"] != "complete" {
        flags.push(format!(
            "content analysis {}",
            terminal(tree["analysis_status"].as_str().unwrap_or("unknown"))
        ));
    }
    if tree["has_missing_root"] == true {
        flags.push("root missing".into());
    }
    if tree["has_relationship_cycle"] == true {
        flags.push("relationship cycle".into());
    }
    if let Some(n) = tree["duplicate_file_count"].as_u64().filter(|n| *n > 0) {
        flags.push(format!("{} duplicate files", number(n)));
    }
    if flags.is_empty() {
        String::new()
    } else {
        format!(" | {}", flags.join(", "))
    }
}

fn snapshot(payload: &Value, out: &mut dyn Write) -> Result<()> {
    let totals = &payload["totals"];
    writeln!(out, "Codex task storage snapshot")?;
    writeln!(
        out,
        "Corpus: {} | Files: {} | Root {} | Descendants {}\n\nRoots:",
        bytes(&totals["total_bytes"]),
        number(totals["physical_file_count"].as_u64().unwrap_or_default()),
        bytes(&totals["root_bytes"]),
        bytes(&totals["descendant_bytes"])
    )?;
    for root in payload["roots"]
        .as_array()
        .context("missing storage roots")?
    {
        writeln!(
            out,
            "{:>12} {:>3} {:>5} files {:>12} {}",
            root["storage_state"].as_str().unwrap_or("unknown"),
            if root["exists"] == false { "no" } else { "yes" },
            root["jsonl_count"].as_u64().unwrap_or_default(),
            bytes(&root["total_bytes"]),
            terminal(root["path"].as_str().unwrap_or(""))
        )?;
    }
    writeln!(out, "\nTask trees:")?;
    for tree in payload["task_trees"]
        .as_array()
        .context("missing storage trees")?
    {
        let label = |a: &str, b: &str, fallback: &str| {
            terminal(
                [a, b]
                    .iter()
                    .filter_map(|&k| tree[k].as_str())
                    .find(|s| !s.is_empty())
                    .unwrap_or(fallback),
            )
        };
        writeln!(
            out,
            "{:>12} total | root {:>12} | desc {:>12} ({}) | {} | {}{}",
            bytes(&tree["total_bytes"]),
            bytes(&tree["root_bytes"]),
            bytes(&tree["descendant_bytes"]),
            number(tree["descendant_count"].as_u64().unwrap_or_default()),
            label("project_label", "project_key", "Unassigned"),
            label("title", "root_task_id", ""),
            flags(tree)
        )?;
    }
    Ok(())
}
