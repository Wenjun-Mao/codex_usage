use anyhow::Result;
use chrono::{DateTime, FixedOffset, NaiveDate, SecondsFormat};
use regex::Regex;
use rusqlite::Connection;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    sync::LazyLock,
};
use usage_query::{Project, Selection, transitions};
use usage_view::{escape, number};

fn count(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}
fn failed(status: &Value) -> bool {
    matches!(
        status["last_capture_outcome"].as_str(),
        Some("failed" | "interrupted")
    )
}

pub fn warning(status: &Value) -> String {
    let c = &status["coverage"];
    let image = &status["image_backfill"];
    let mut notes = Vec::new();
    if failed(status) {
        notes.push("Latest capture did not finish. Recent activity may be missing.".into());
    }
    if c["complete"] != true {
        notes.push("Language totals may be incomplete. Only verified usage is included.".into());
        let stale = count(&c["stale_sources"]);
        if stale > 0 {
            notes.push(format!(
                "{} {} could not be fully verified.",
                number(stale),
                if stale == 1 { "source" } else { "sources" }
            ));
        }
        let pending = count(&c["pending_files"]);
        if pending > 0 {
            let pct = format!("{:.1}", c["fraction"].as_f64().unwrap_or_default() * 100.);
            if pct != "100.0" {
                notes.push(format!("Baseline capture is {pct}% complete by file size."));
            }
            notes.push(format!(
                "Files pending: {} ({} bytes).",
                number(pending),
                number(count(&c["pending_bytes"]))
            ));
        }
    }
    let gap = count(&c["history_gap_sources"]);
    if gap > 0 {
        notes.push(format!("Missing opening history in {} continuation sources. Verified later usage is included; usage before the first verifiable counter is unknown.",number(gap)));
    }
    if image["complete"] != true {
        notes.push(format!("Historical image coverage is incomplete: {} complete, {} pending, {} unavailable task owners across {} artifacts.",
            number(count(&image["tasks_completed"])),number(count(&image["pending_tasks"])),number(count(&image["tasks_unavailable"])),number(count(&image["artifacts_total"]))));
    }
    if notes.is_empty() {
        return String::new();
    }
    format!(
        "<div class=\"notice warning\" role=\"status\"><strong>Incomplete ledger coverage.</strong> {}</div>",
        escape(&notes.join(" "))
    )
}

static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[/\\]|\p{C}|\p{Zl}|\p{Zp}|[a-f\d]{8}-(?:[a-f\d]{4}-){3}[a-f\d]{12}").unwrap()
});

type Labels = BTreeMap<String, NaiveDate>;

fn summarize(labels: &Labels, dated: bool) -> String {
    let mut entries: Vec<_> = labels.iter().collect();
    entries.sort_by_key(|(name, date)| (std::cmp::Reverse(*date), name.to_lowercase(), *name));
    let names: Vec<_> = entries
        .iter()
        .take(6)
        .map(|(k, d)| {
            if dated {
                format!("{k} ({d})")
            } else {
                k.to_string()
            }
        })
        .collect();
    let mut result = names.join(", ");
    if labels.len() > 6 {
        write!(result, " and {} more", labels.len() - 6).unwrap();
    }
    result
}

#[test]
fn warning_limit_keeps_newest_then_breaks_ties_by_name() {
    let older = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
    let mut labels: Labels = ["aa", "AA", "B", "c", "D", "e"]
        .map(|k| (k.to_string(), older))
        .into();
    assert_eq!(summarize(&labels, false), "AA, aa, B, c, D, e");
    labels.insert("Zulu".into(), older.succ_opt().unwrap());
    assert_eq!(
        summarize(&labels, false),
        "Zulu, AA, aa, B, c, D and 1 more"
    );
    let dated = summarize(&labels, true);
    assert!(dated.starts_with("Zulu (2026-12-02), AA (2026-12-01)"));
    assert!(dated.ends_with("D (2026-12-01) and 1 more"));
}

fn headline(status: &Value) -> String {
    let coverage = &status["coverage"];
    if coverage["complete"] == true && !failed(status) {
        return String::new();
    }
    let mut text = if failed(status) {
        String::from("Latest capture did not finish.")
    } else {
        String::from("Partial history.")
    };
    let pending = count(&coverage["pending_files"]);
    if pending > 0 {
        write!(
            text,
            " {} {} pending.",
            number(pending),
            if pending == 1 { "file" } else { "files" }
        )
        .unwrap();
    }
    format!(
        r#"<p class="capture-coverage" role="status">{text} Totals include verified usage only.</p>"#
    )
}

pub(super) struct ProjectCoverage {
    pub headline: String,
    pub notice: String,
    pub pending_roots: BTreeMap<String, NaiveDate>,
}

/// Stable grouping keys only, for matching rows in the same pinned snapshot.
/// They are private join keys, not labels to include in a public projection.
pub fn pending_project_keys(
    db: &Connection,
    s: &Selection,
    status: &Value,
) -> Result<BTreeSet<String>> {
    Ok(projects(db, s, status)?.pending_roots.into_keys().collect())
}

// Never guess a project from a stale path, nor infer the missing event's date.
pub(super) fn projects(db: &Connection, s: &Selection, status: &Value) -> Result<ProjectCoverage> {
    let mut coverage = ProjectCoverage {
        headline: headline(status),
        notice: String::new(),
        pending_roots: BTreeMap::new(),
    };
    let mut notes = Vec::new();
    if status["coverage"]["complete"] != true {
        let mut stmt=db.prepare("select s.is_missing,s.stale_reason='paginated_history_opening_counter_unavailable' and s.size_bytes<=g.captured_size,
            e.task_id,e.parent_task_id,e.timestamp,p.project_key,p.label,c.project_aliases_json,
            e.usage_role='root' and s.size_bytes>g.captured_size
            from ledger_sources s
            left join ledger_generations g on g.source_id=s.source_id and g.status='trusted'
            left join ledger_usage_events e on e.generation_id=g.generation_id and e.source_record_index=g.record_count-1
            left join ledger_contexts c on c.context_id=e.context_id
            left join ledger_projects p on p.project_id=c.project_id
            where (s.is_missing=0 and (s.is_stale or s.size_bytes>coalesce(g.captured_size,0)))
               or (s.is_missing=1 and g.generation_id is not null and (s.is_stale or s.size_bytes>g.captured_size))")?;
        let moves = if s.transitions {
            transitions(db)?
        } else {
            vec![]
        };
        let mut rows = stmt.query([])?;
        let (mut pending, mut openings, mut retained) =
            (Labels::new(), Labels::new(), Labels::new());
        let mut unnamed = 0_u64;
        while let Some(row) = rows.next()? {
            let txt = |i| {
                row.get_ref(i)
                    .ok()
                    .and_then(|v| v.as_str().ok())
                    .unwrap_or("")
            };
            let (task, parent) = (txt(2), txt(3));
            let Ok(at) = DateTime::parse_from_rfc3339(txt(4)) else {
                unnamed += 1;
                continue;
            };
            let Ok(aliases) = serde_json::from_str::<Vec<String>>(txt(7)) else {
                unnamed += 1;
                continue;
            };
            let mut p = Project {
                key: txt(5).into(),
                label: txt(6).into(),
                aliases,
                git: false,
            };
            if p.key.is_empty() || p.label.is_empty() {
                unnamed += 1;
                continue;
            }
            if let Some(m) = moves.iter().rev().find(|m| {
                m.source == p.key
                    && m.at_us <= at.timestamp_micros()
                    && (m.tasks.is_empty() || m.tasks.iter().any(|k| k == task))
            }) {
                p.aliases.push(p.key);
                p.key = m.target.key.clone();
                p.label = m.target.label.clone();
            }
            if !p.selected(&s.projects) {
                continue;
            }
            if ["", "unknown", task, parent].contains(&p.label.as_str())
                || p.label.chars().count() > 96
                || PRIVATE.is_match(&p.label)
            {
                unnamed += 1;
                continue;
            }
            let day = at.with_timezone(&s.timezone).date_naive();
            let target = if row.get::<_, bool>(0)? {
                &mut retained
            } else if row.get::<_, Option<bool>>(1)?.unwrap_or(false) {
                &mut openings
            } else {
                // Only a known root with unread bytes can mark a row. A
                // subagent may inherit a different project from its parent.
                if row.get::<_, bool>(8)? {
                    let entry = coverage.pending_roots.entry(p.key).or_insert(day);
                    *entry = day.max(*entry);
                }
                &mut pending
            };
            let item = target.entry(p.label).or_insert(day);
            *item = day.max(*item);
        }
        if !pending.is_empty() {
            notes.push(format!(
                "Last verified entries in pending files: {}.",
                summarize(&pending, true)
            ));
        }
        if !openings.is_empty() {
            notes.push(format!(
                "Missing opening history: {}. Verified later usage is included.",
                summarize(&openings, false)
            ));
        }
        if retained.len() > 6 {
            notes.push(format!(
                "Missing files affect retained history for {} project labels.",
                number(retained.len())
            ));
        } else if !retained.is_empty() {
            notes.push(format!(
                "Last verified entries in retained histories with missing files: {}.",
                summarize(&retained, true)
            ));
        }
        if unnamed > 0 {
            notes.push(format!(
                "Across all projects, {} incomplete {} no verified project label.",
                number(unnamed),
                if unnamed == 1 {
                    "history has"
                } else {
                    "histories have"
                }
            ));
        }
        if !notes.is_empty() {
            notes.push(
                "Usage may be incomplete. The dates of any missing usage are unknown.".into(),
            );
        }
    }
    if failed(status) {
        if notes.is_empty() {
            notes.push("Recent activity may be missing.".into());
        }
        notes.insert(0, "Latest capture did not finish.".into());
    }
    if !notes.is_empty() {
        coverage.notice = format!(
            "<p class=\"notice warning\">{}</p>",
            escape(&notes.join(" "))
        );
    }
    Ok(coverage)
}

fn move_time(at: DateTime<FixedOffset>) -> String {
    // Match the transition ledger's ISO display, including trailing microseconds.
    let nanos = at.timestamp_subsec_nanos();
    let precision = if nanos == 0 || !nanos.is_multiple_of(1000) {
        SecondsFormat::AutoSi
    } else {
        SecondsFormat::Micros
    };
    at.to_rfc3339_opts(precision, false)
}

#[test]
fn move_times_preserve_fraction_precision_and_offset() {
    for (input, expected) in [
        ("12:00:00Z", "12:00:00+00:00"),
        ("12:00:00.943Z", "12:00:00.943000+00:00"),
        ("12:00:00.123456-05:00", "12:00:00.123456-05:00"),
        ("12:00:00.123456789Z", "12:00:00.123456789+00:00"),
    ] {
        let at = DateTime::parse_from_rfc3339(&format!("2026-07-20T{input}")).unwrap();
        assert_eq!(move_time(at), format!("2026-07-20T{expected}"));
    }
}

pub fn moves(db: &Connection, s: &Selection) -> Result<String> {
    if !s.transitions {
        return Ok(String::new());
    }
    let mut stmt=db.prepare("select source_label,target_label,effective_from,confidence from ledger_transitions order by effective_from,source_key,target_key")?;
    let mut rows = stmt.query([])?;
    let mut items = String::new();
    while let Some(row) = rows.next()? {
        let Ok(at) = DateTime::parse_from_rfc3339(row.get_ref(2)?.as_str()?) else {
            continue;
        };
        write!(
            items,
            "<tr><td>{}</td><td>{}</td><td>{}</td><td class=\"num\">{}</td></tr>",
            escape(row.get_ref(0)?.as_str()?),
            escape(row.get_ref(1)?.as_str()?),
            move_time(at),
            row.get::<_, i64>(3)?
        )
        .unwrap();
    }
    if items.is_empty() {
        return Ok(items);
    }
    Ok(format!(
        r#"<section class="section"><h2>Project Transitions</h2><p class="muted">Usage is split at verified local repository switch points.</p><div class="table-wrap"><table><thead><tr><th>From</th><th>To</th><th>Effective From</th><th class="num">Confidence</th></tr></thead><tbody>{items}</tbody></table></div></section>"#
    ))
}
