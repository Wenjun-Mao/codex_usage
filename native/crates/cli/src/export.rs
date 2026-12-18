//! The dashboard owns the embedded, script-free usage view. Adapt only its
//! fixed structural boundaries; never treat user-provided labels as markup.
mod storage;
#[cfg(test)]
mod tests;

use crate::{Request, projects::Transitions};
use anyhow::{Context, Result, ensure};
use chrono::SecondsFormat;
use regex::Regex;
use serde_json::Value;
use std::{fmt::Write, path::Path};
use usage_view::escape;

const EMBEDDED: &str = r#"<main class="report-shell report-shell-embedded">"#;
const USAGE: &str = r#"<section id="report-usage""#;
const MOVES: &str = r#"<section class="section"><h2>Project Transitions</h2>"#;
const FILE_STYLES: &str = r#"<style>
    .report-shell > .summary-line { overflow-wrap: anywhere; }
    .report-shell a[aria-disabled="true"] { cursor: default; }
    @media print {
      .report-shell .report-view-tabs { display: none; }
      .report-shell .report-view { display: block !important; }
    }
  </style>"#;
const TARGETS: &str = concat!(
    r#"<span id="report-view-usage" class="report-view-target report-view-target-usage" aria-hidden="true"></span>"#,
    r#"<span id="report-view-task-storage" class="report-view-target report-view-target-storage" aria-hidden="true"></span>"#,
);
const TABS: &str = concat!(
    r#"<nav class="report-view-tabs" aria-label="Report views">"#,
    r##"<a class="report-view-tab report-view-tab-usage" data-report-view-link="usage" href="#report-view-usage" aria-controls="report-usage">Usage</a>"##,
    r##"<a class="report-view-tab report-view-tab-storage" data-report-view-link="task-storage" href="#report-view-task-storage" aria-controls="report-task-storage">Task Storage</a>"##,
    "</nav>",
);

pub fn standalone(
    request: &Request,
    path: &Path,
    stats: &Value,
    response: &Value,
) -> Result<String> {
    let html = response["html"]
        .as_str()
        .context("dashboard returned no HTML report")?;
    let (head, body) = html
        .split_once(EMBEDDED)
        .context("missing embedded report shell")?;
    let (styles, opening) = head
        .split_once("</head>")
        .context("missing dashboard head")?;
    let (notice, body) = body
        .split_once(USAGE)
        .context("missing dashboard usage view")?;
    let (usage, tail) = body.rsplit_once("</main>").context("unclosed dashboard")?;
    let mut doc = String::with_capacity(html.len());
    write!(
        doc,
        "{styles}  {FILE_STYLES}\n</head>{opening}<main class=\"report-shell\">\n    {TARGETS}\n    <h1>Codex Usage Report</h1>\n    {notice}"
    )?;
    write_header(&mut doc, request, stats)?;
    write!(doc, "\n    {TABS}\n    {USAGE}")?;

    // No receipt is issued for file exports. Keep local fragment links and
    // hover/focus targets, but never emit a live extension command.
    let command = Regex::new(r#" href="command:codexUsage\.[^"]*""#)?;
    let usage = command.replace_all(usage.trim_end(), r#" aria-disabled="true""#);
    let s = &request.selection;
    let range = if s.kind == "custom" {
        &s.label
    } else {
        &s.kind
    };
    let usage = usage.replacen(
        &format!("Usage range: {} |", escape(&s.label)),
        &format!("Usage range: {} |", escape(range)),
        1,
    );
    let moves = selected_moves(request, path, response)?;
    write_usage(&mut doc, &usage, &moves)?;
    let snapshot = usage_storage::snapshot(&request.fixture.home, request.projects())?;
    doc.push_str("\n    ");
    storage::render(&mut doc, snapshot)?;
    write!(doc, "\n  </main>{tail}")?;
    Ok(doc)
}

fn write_header(doc: &mut String, request: &Request, stats: &Value) -> Result<()> {
    let s = &request.selection;
    let generated = s
        .now
        .with_timezone(&s.timezone)
        .to_rfc3339_opts(SecondsFormat::Micros, false);
    let project = if request.projects().is_empty() {
        "All Projects".into()
    } else {
        request.projects().join(", ")
    };
    let sessions = request
        .fixture
        .roots
        .iter()
        .map(|path| path.to_string_lossy())
        .collect::<Vec<_>>()
        .join(", ");
    let current = stats["files_current"]
        .as_u64()
        .context("missing file count")?;
    let archived = stats["files_archived"]
        .as_u64()
        .context("missing archive count")?;
    let missing = stats["files_missing_retained"]
        .as_u64()
        .context("missing retained count")?;
    let mut summary = format!("Files scanned: {current}");
    if archived > 0 {
        write!(summary, " | Archived files included: {archived}")?;
    }
    if missing > 0 {
        write!(
            summary,
            " | Retained missing files: {missing} | Newer token details may be unavailable until source files are restored"
        )?;
    }
    write!(
        doc,
        r#"
    <div class="muted summary-line">Generated {generated}</div>
    <div class="muted summary-line">{} | {}</div>
    <div class="muted summary-line">Projects: {}</div>
    <div class="muted summary-line">Sessions: {}</div>
    <div class="muted summary-line">{summary}</div>"#,
        escape(&s.label),
        escape(s.timezone.name()),
        escape(&project),
        escape(&sessions)
    )?;
    Ok(())
}

fn selected_moves(request: &Request, path: &Path, response: &Value) -> Result<Vec<Value>> {
    if !request.selection.transitions {
        return Ok(vec![]);
    }
    let mut db = usage_ledger::open_reader(path)?;
    let tx = db.transaction()?;
    ensure!(
        response["ledger_revision"].as_i64() == Some(usage_ledger::revision(&tx)?),
        "ledger changed during export; retry the report"
    );
    let moves = Transitions::for_selection(&tx, &request.selection)?;
    tx.commit()?;
    Ok(moves)
}

fn write_usage(doc: &mut String, usage: &str, moves: &[Value]) -> Result<()> {
    // The embedded dashboard currently includes *all* transitions. A project
    // or date selection must not leak unrelated projects in the standalone file.
    let (before, after) = if let Some((before, rest)) = usage.split_once(MOVES) {
        let (_, after) = rest
            .split_once("</section>")
            .context("incomplete transition section")?;
        (before, after)
    } else {
        (
            usage
                .strip_suffix("</section>")
                .context("unclosed usage view")?,
            "</section>",
        )
    };
    ensure!(
        ![before, after]
            .iter()
            .any(|s| s.contains("<h2>Project Transitions</h2>")),
        "unexpected dashboard transition markup"
    );
    doc.push_str(before);
    if !moves.is_empty() {
        doc.push_str(MOVES);
        doc.push_str(concat!(
            r#"<p class="muted">Usage is split at verified local repository switch points.</p>"#,
            r#"<div class="table-wrap"><table><thead><tr><th>From</th><th>To</th><th>Effective From</th><th class="num">Confidence</th></tr></thead><tbody>"#
        ));
        for rule in moves {
            let field = |key: &str| {
                rule[key]
                    .as_str()
                    .map(escape)
                    .context("invalid project transition")
            };
            write!(
                doc,
                r#"<tr><td>{}</td><td>{}</td><td>{}</td><td class="num">{}</td></tr>"#,
                field("source_label")?,
                field("target_label")?,
                field("effective_from")?,
                rule["confidence"]
                    .as_i64()
                    .context("invalid transition confidence")?
            )?;
        }
        doc.push_str("</tbody></table></div></section>");
    }
    doc.push_str(after);
    Ok(())
}
