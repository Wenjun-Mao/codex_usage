//! Standalone projection of the storage snapshot. Share scope, order, byte
//! counts and analysis status with "storage snapshot"; never scan contents.
use crate::storage::format_bytes as bytes;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::fmt::Write;
use usage_view::{escape, number};

#[derive(Deserialize)]
struct Snapshot {
    schema_version: u32,
    totals: Totals,
    task_trees: Vec<Tree>,
    diagnostics: Vec<String>,
}

#[derive(Deserialize)]
struct Totals {
    total_bytes: u64,
    physical_file_count: u64,
}

#[derive(Deserialize)]
struct Tree {
    root_task_id: String,
    title: String,
    project_key: String,
    project_label: String,
    root_bytes: u64,
    descendant_bytes: u64,
    descendant_count: u64,
    total_bytes: u64,
    share: f64,
    active_file_count: u64,
    archived_file_count: u64,
    has_missing_root: bool,
    has_relationship_cycle: bool,
    duplicate_file_count: u64,
    metadata_diagnostics: Vec<String>,
    is_large_root: bool,
    is_large_tree: bool,
    analysis_status: String,
    compacted_bytes: u64,
    embedded_media_occurrence_count: u64,
    has_history_amplification: bool,
    has_media_amplification: bool,
    has_active_root_history_risk: bool,
}

impl Tree {
    fn title(&self) -> &str {
        if !self.title.is_empty() {
            &self.title
        } else if !self.root_task_id.is_empty() {
            &self.root_task_id
        } else {
            "Unknown root"
        }
    }

    fn project(&self) -> &str {
        if !self.project_label.is_empty() {
            &self.project_label
        } else if !self.project_key.is_empty() {
            &self.project_key
        } else {
            "Unassigned"
        }
    }

    fn state(&self) -> String {
        let mut states = vec![];
        if self.active_file_count > 0 {
            states.push("Active");
        }
        if self.archived_file_count > 0 {
            states.push("Archived");
        }
        if self.has_missing_root {
            states.push("Root missing");
        }
        if states.is_empty() {
            return "Unknown".into();
        }
        states.join(" + ")
    }

    fn badges(&self) -> String {
        let mut badges = Vec::new();
        for (show, css, label) in [
            (self.is_large_root, "warn", "High inherited root"),
            (self.is_large_tree, "warn", "Large task tree"),
            (
                self.has_history_amplification,
                "warn",
                "History amplification",
            ),
            (self.has_media_amplification, "warn", "Inline media"),
            (
                self.has_active_root_history_risk,
                "warn",
                "Active root history risk",
            ),
        ] {
            if show {
                badges.push(format!(
                    r#"<span class="storage-badge {css}">{label}</span>"#
                ));
            }
        }
        if self.analysis_status != "complete" {
            badges.push(format!(
                r#"<span class="storage-badge">Analysis {}</span>"#,
                escape(&self.analysis_status.replace('_', " "))
            ));
        }
        for (show, label) in [
            (self.has_missing_root, "Root missing"),
            (self.has_relationship_cycle, "Relationship cycle"),
        ] {
            if show {
                badges.push(format!(
                    r#"<span class="storage-badge danger">{label}</span>"#
                ));
            }
        }
        let count = self.duplicate_file_count;
        if count > 0 {
            badges.push(format!(
                r#"<span class="storage-badge">{} duplicate file{}</span>"#,
                number(count),
                plural(count)
            ));
        }
        if !self.metadata_diagnostics.is_empty() {
            badges.push(format!(
                r#"<span class="storage-badge" title="{}">Diagnostics</span>"#,
                escape(&self.metadata_diagnostics.join("; "))
            ));
        }
        if badges.is_empty() {
            return r#"<span class="muted">-</span>"#.into();
        }
        badges.join(" ")
    }

    fn row(&self, out: &mut String) -> std::fmt::Result {
        let mut short = self.root_task_id.chars().take(12).collect::<String>();
        if short.len() < self.root_task_id.len() {
            short.push_str("...");
        }
        write!(
            out,
            concat!(
                r#"<tr data-storage-tree-id="{}" data-storage-analysis-status="{}">"#,
                r#"<td><span class="storage-task-title">{}</span> <code>{}</code></td>"#,
                r#"<td>{}</td><td class="num">{}</td><td class="num">{} ({})</td>"#,
                r#"<td class="num">{}</td><td>{}</td><td class="num">{:.1}%</td><td>{}</td></tr>"#
            ),
            escape(&self.root_task_id),
            escape(&self.analysis_status),
            escape(self.title()),
            escape(&short),
            escape(self.project()),
            bytes(self.root_bytes),
            bytes(self.descendant_bytes),
            number(self.descendant_count),
            bytes(self.total_bytes),
            self.state(),
            self.share * 100.0,
            self.badges()
        )
    }

    fn bar(&self, out: &mut String, max_bytes: u64) -> std::fmt::Result {
        let total = self.total_bytes;
        let outer = total as f64 / max_bytes as f64 * 100.;
        let root = if total == 0 {
            0.
        } else {
            self.root_bytes as f64 / total as f64 * 100.
        };
        let shape = match (self.root_bytes, self.descendant_bytes) {
            (0, _) => "storage-descendant-only",
            (_, 0) => "storage-root-only",
            _ => "storage-has-boundary",
        };
        let title = escape(self.title());
        let detail = format!(
            "Root {} | Descendants {} ({}) | Total {}",
            bytes(self.root_bytes),
            bytes(self.descendant_bytes),
            number(self.descendant_count),
            bytes(total)
        );
        write!(
            out,
            concat!(
                r#"<div class="storage-bar-row"><span class="storage-bar-label" title="{0}">{0}</span>"#,
                r#"<div class="storage-track"><span class="storage-stack {1}" style="width:{2:.4}%" "#,
                r#"tabindex="0" aria-label="{0}, {3}">"#,
                r#"<span class="storage-segment storage-root-segment" style="width:{4:.4}%"></span>"#,
                r#"<span class="storage-segment storage-descendant-segment" style="width:{5:.4}%"></span>"#,
                r#"<span class="chart-tooltip" aria-hidden="true"><span class="chart-tooltip-main">{0}</span>"#,
                r#"<span class="chart-tooltip-detail">{6}</span></span></span></div>"#,
                r#"<span class="storage-bar-value">{7}</span></div>"#
            ),
            title,
            shape,
            outer,
            detail.replace(" | ", ", "),
            root,
            100. - root,
            detail,
            bytes(total)
        )
    }
}

fn plural(n: u64) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn amplification(out: &mut String, trees: &[Tree]) -> std::fmt::Result {
    let mut count = 0;
    let mut compacted = 0;
    let mut media = 0;
    let mut incomplete = 0;
    for tree in trees {
        if tree.analysis_status != "complete" {
            incomplete += 1;
        }
        if tree.has_history_amplification {
            count += 1;
            compacted += tree.compacted_bytes;
            media += tree.embedded_media_occurrence_count;
        }
    }
    if count == 0 && incomplete == 0 {
        return Ok(());
    }
    out.push_str(r#"<p class="notice storage-amplification-callout">"#);
    if count > 0 {
        write!(
            out,
            "History amplification detected in {} task tree{}: {} is repeated compacted history.",
            number(count),
            plural(count),
            bytes(compacted)
        )?;
        if media > 0 {
            write!(
                out,
                " Inline media appears {} times inside compacted history.",
                number(media)
            )?;
        }
    } else {
        write!(
            out,
            "History amplification is unknown for {} task tree{} until content analysis completes.",
            number(incomplete),
            plural(incomplete)
        )?;
    }
    out.push_str("</p>");
    Ok(())
}

fn chart(out: &mut String, trees: &[Tree]) -> std::fmt::Result {
    out.push_str(concat!(
        r#"<div class="storage-chart-scroll">"#,
        r#"<div class="storage-chart" role="group" aria-label="Largest task storage trees">"#
    ));
    let top = &trees[..trees.len().min(12)];
    let max = top
        .iter()
        .map(|tree| tree.total_bytes)
        .max()
        .unwrap_or(0)
        .max(1);
    for tree in top {
        tree.bar(out, max)?;
    }
    out.push_str(concat!(
        r#"<div class="storage-legend" aria-label="Storage role colors">"#,
        r#"<span><i class="storage-swatch storage-root-swatch" aria-hidden="true"></i>Root task JSONL</span>"#,
        r#"<span><i class="storage-swatch storage-descendant-swatch" aria-hidden="true"></i>Structured subagents</span>"#,
        "</div></div></div>"
    ));
    Ok(())
}

pub(super) fn render(out: &mut String, snapshot: Value) -> Result<()> {
    let view: Snapshot =
        serde_json::from_value(snapshot).context("invalid task storage snapshot")?;
    ensure!(view.schema_version == 4, "unsupported task storage schema");
    out.push_str(concat!(
        r#"<section id="report-task-storage" class="report-view report-view-task-storage" data-report-view="task-storage" aria-label="Task Storage">"#,
        r#"<section class="section task-storage-section" data-report-section="task-storage"><h2>Task Storage</h2>"#,
        r#"<p class="muted storage-intro">Current local storage. Date range does not affect storage; "#,
        "selected project filters do. Root task token usage includes side chats stored in the parent task.</p>"
    ));
    let trees = &view.task_trees;
    if trees.is_empty() {
        out.push_str(r#"<p class="notice">No task storage was found for the selected projects.</p></section></section>"#);
        return Ok(());
    }
    let archived = trees
        .iter()
        .map(|tree| tree.archived_file_count)
        .sum::<u64>();
    write!(
        out,
        r#"<p class="muted storage-summary">{} across {} files"#,
        bytes(view.totals.total_bytes),
        number(view.totals.physical_file_count)
    )?;
    if archived > 0 {
        write!(out, " ({} archived included)", number(archived))?;
    }
    out.push_str("</p>");
    amplification(out, trees)?;
    chart(out, trees)?;
    out.push_str(concat!(
        r#"<section class="report-table-section" data-report-section="task-storage-details">"#,
        r#"<h3>Task Storage Details</h3><div class="table-wrap"><table><thead><tr>"#,
        r#"<th>Task</th><th>Project</th><th class="num">Root</th><th class="num">Descendants</th>"#,
        r#"<th class="num">Total</th><th>State</th><th class="num">Share</th><th>Flags</th>"#,
        "</tr></thead><tbody>"
    ));
    for tree in trees {
        tree.row(out)?;
    }
    out.push_str("</tbody></table></div></section>");
    if !view.diagnostics.is_empty() {
        write!(
            out,
            r#"<p class="muted storage-diagnostics">Snapshot diagnostics: {}</p>"#,
            escape(&view.diagnostics.join("; "))
        )?;
    }
    out.push_str("</section></section>");
    Ok(())
}
