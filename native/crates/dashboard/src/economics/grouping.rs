//! Optional private-host display of repeated QA runs. Group only the rows;
//! each project's measurements, keys and filter membership stay independent.
use super::project;
use anyhow::{Result, ensure};
use regex::{Regex, RegexBuilder};
use serde::Deserialize;
use serde_json::Value;
use std::fmt::Write;
use usage_query::Group;
use usage_view::{escape, number};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    heading: String,
    label: String,
    patterns: Vec<(String, String)>,
}

struct Matcher {
    title: String,
    regex: Regex,
}

impl Matcher {
    fn compile((title, pattern): (String, String)) -> Result<Self> {
        ensure!(!title.is_empty() && title.len() <= 128 && pattern.len() <= 2048);
        let regex = RegexBuilder::new(&format!(r"\A(?:{pattern})\z"))
            .size_limit(128 * 1024)
            .build()?;
        ensure!(regex.static_captures_len() == Some(5) && regex.captures_len() == 5);
        Ok(Self { title, regex })
    }

    fn label(&self, key: &str) -> Option<String> {
        let captures = self.regex.captures(key)?;
        let (_, [year, month, day, id]) = captures.extract();
        if [year.len(), month.len(), day.len()] != [4, 2, 2]
            || ![year, month, day]
                .iter()
                .all(|v| v.bytes().all(|c| c.is_ascii_digit()))
            || !(1..=128).contains(&id.len())
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        {
            return None;
        }
        Some(format!("{} / {year}-{month}-{day} / {id}", self.title))
    }
}

pub(super) fn append(html: &mut String, rows: Vec<(&str, &Group)>, config: &Value) -> Result<()> {
    let Config {
        heading,
        label,
        patterns,
    } = serde_json::from_value(config.clone())?;
    ensure!(!heading.is_empty() && !label.is_empty() && (1..=12).contains(&patterns.len()));
    let matchers = patterns
        .into_iter()
        .map(Matcher::compile)
        .collect::<Result<Vec<_>>>()?;
    let mut ordinary = Vec::new();
    let mut runs = Vec::new();
    let mut total = 0;
    for (key, row) in rows {
        if row.label == label
            && let Some(name) = matchers.iter().find_map(|m| m.label(key))
        {
            runs.push((row, name));
            total += row.total.total();
        } else {
            ordinary.push(row);
        }
    }
    // A tied standalone project stays ahead of the grouped rows.
    let position = ordinary.partition_point(|row| row.total.total() >= total);
    for row in &ordinary[..position] {
        html.push_str(&project(row, &row.label));
    }
    if !runs.is_empty() {
        let noun = if runs.len() == 1 { "run" } else { "runs" };
        write!(
            html,
            r#"<details class="project-economics-qa-group"><summary><span>{}</span><span class="project-economics-project-summary">{} tokens | {} {noun}</span></summary><div class="project-economics-qa-runs">"#,
            escape(&heading),
            number(total),
            number(runs.len())
        )?;
        for (row, name) in runs {
            html.push_str(&project(row, &name));
        }
        html.push_str("</div></details>");
    }
    for row in &ordinary[position..] {
        html.push_str(&project(row, &row.label));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use usage_query::Usage;

    fn config() -> Value {
        json!({"heading":"<QA>","label":"output","patterns":[["A & B",r"/tmp/(\d{4})(\d\d)(\d\d)/(.+)"]]})
    }

    #[test]
    fn only_whole_approved_run_paths_are_folded_without_changing_usage() -> Result<()> {
        let mut data = Usage::default();
        for (key, label, sum) in [
            ("1", "Tie", 1500),
            ("/tmp/20261001/aa", "output", 1300),
            ("/tmp/20260925/b-1", "output", 200),
            ("/tmp/20260925/another", "Standalone", 90),
            ("/tmp/20260925/nested/log", "output", 10),
            ("x/tmp/20260925/pre", "output", 8),
        ] {
            let row = data.projects.entry(key.into()).or_default();
            row.label = label.into();
            row.total.tokens[5] = sum;
        }
        let mut s = String::new();
        append(&mut s, data.by_tokens(), &config())?;
        assert_eq!(
            s.matches(r#"<details class="project-economics-project">"#)
                .count(),
            6
        );
        let order = [
            "Tie",
            "&lt;QA&gt;",
            "1,500 tokens | 2 runs",
            "A &amp; B / 2026-10-01 / aa",
            "A &amp; B / 2026-09-25 / b-1",
            "Standalone",
        ];
        let mut rest = s.as_str();
        for text in order {
            rest = rest.split_once(text).unwrap().1;
        }
        assert!(!s.contains("/tmp/"));
        assert_eq!(data.projects["/tmp/20261001/aa"].label, "output");
        assert_eq!(data.projects.len(), 6);
        Ok(())
    }

    #[test]
    fn empty_group_has_no_card_and_unbounded_or_missing_captures_are_refused() -> Result<()> {
        let mut s = String::new();
        append(&mut s, vec![], &config())?;
        assert!(s.is_empty());
        for pattern in [
            "(a)",
            "[",
            "(a)(b)(c)(d)?",
            "(a)(b)(c)(d)".repeat(180).as_str(),
        ] {
            let mut cfg = config();
            cfg["patterns"][0][1] = json!(pattern);
            assert!(append(&mut s, vec![], &cfg).is_err());
        }
        Ok(())
    }
}
