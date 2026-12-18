use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Datelike, Days, Duration, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt::Write;
pub type Query = BTreeMap<String, Vec<String>>;

pub fn first<'a>(query: &'a Query, key: &str) -> Option<&'a str> {
    query.get(key)?.first().map(String::as_str)
}

pub fn parse_date(s: &str) -> Result<NaiveDate> {
    ensure!(
        s.len() == 10
            && s.bytes().enumerate().all(|(i, c)| if i == 4 || i == 7 {
                c == b'-'
            } else {
                c.is_ascii_digit()
            }),
        "date must use YYYY-MM-DD"
    );
    let date = NaiveDate::parse_from_str(s, "%Y-%m-%d").context("invalid calendar date")?;
    ensure!(date.year() > 0, "year zero is invalid");
    Ok(date)
}

// Pick the earlier instant on a fold. On a midnight gap, use the
// pre-transition offset, including historical whole-day jumps.
pub fn midnight(tz: Tz, d: NaiveDate) -> Result<DateTime<Utc>> {
    let local = d.and_hms_opt(0, 0, 0).unwrap();
    for minutes in 0..=1440 {
        let back = Duration::minutes(minutes);
        if let Some(t) = tz.from_local_datetime(&(local - back)).earliest() {
            return Ok(t.to_utc() + back);
        }
    }
    bail!("could not resolve local midnight")
}

pub fn calendar_label(a: NaiveDate, b: NaiveDate) -> String {
    let mut s = a.format("%b %-d").to_string();
    if a != b {
        if a.year() != b.year() {
            write!(s, ", {}", a.year()).unwrap();
        }
        s.push('\u{2013}');
        if (a.year(), a.month()) != (b.year(), b.month()) {
            write!(s, "{} ", b.format("%b")).unwrap();
        }
        write!(s, "{}", b.day()).unwrap();
    }
    format!("{s}, {}", b.year())
}

#[derive(Clone, Debug)]
pub struct Selection {
    pub kind: String,
    pub start: Option<NaiveDate>,
    pub end: Option<NaiveDate>,
    pub start_us: Option<i64>,
    pub end_us: Option<i64>,
    pub timezone: Tz,
    pub today: NaiveDate,
    pub now: DateTime<Utc>,
    pub projects: Vec<String>,
    // Image operations already carry final, opaque keys. Only language usage
    // applies the historical whitespace normalization and alias resolution.
    exact_projects: Option<Vec<String>>,
    pub transitions: bool,
    pub theme: String,
    pub label: String,
}

impl Selection {
    pub fn parse(q: &Query, settings: &Value, now: DateTime<Utc>) -> Result<Self> {
        let timezone = match settings["timezone"].as_str().filter(|z| !z.is_empty()) {
            None => system_timezone(),
            Some(z) if matches!(z.to_ascii_lowercase().as_str(), "utc" | "etc/utc" | "z") => {
                chrono_tz::UTC
            }
            Some(z) => z.parse().context("unknown time zone")?,
        };
        let today = now.with_timezone(&timezone).date_naive();
        let kind = first(q, "range").filter(|v| !v.is_empty()).unwrap_or("30d");
        if kind != "custom" {
            ensure!(
                !q.contains_key("start_date") && !q.contains_key("end_date"),
                "dates require range=custom"
            );
        }
        let (start, end, label) = match kind {
            "custom" => {
                let a = parse_date(first(q, "start_date").context("missing start_date")?)?;
                let b = parse_date(first(q, "end_date").context("missing end_date")?)?;
                ensure!(a <= b && b <= today, "invalid date order or future range");
                (Some(a), Some(b), calendar_label(a, b))
            }
            "today" => (Some(today), Some(today), "Today".into()),
            "yesterday" => (today.pred_opt(), today.pred_opt(), "Yesterday".into()),
            "7d" => (
                Some(today - Days::new(6)),
                Some(today),
                "Last 7 days".into(),
            ),
            "30d" => (
                Some(today - Days::new(29)),
                Some(today),
                "Last 30 days".into(),
            ),
            "month" => {
                let a = today.with_day(1).unwrap();
                let b = (a + Days::new(32)).with_day(1).unwrap().pred_opt();
                (Some(a), b, "This month".into())
            }
            "all" => (None, None, "All time".into()),
            _ => bail!("unknown range"),
        };
        let start_us = start
            .map(|d| midnight(timezone, d))
            .transpose()?
            .map(|d| d.timestamp_micros());
        let end_us = end
            .map(|d| midnight(timezone, d.succ_opt().context("end date too large")?))
            .transpose()?
            .map(|d| d.timestamp_micros());
        let mut exact = q
            .get("project_key")
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>();
        exact.sort();
        exact.dedup();
        let mut projects = exact
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>();
        projects.sort();
        projects.dedup();
        let theme = first(q, "theme")
            .filter(|v| !v.is_empty())
            .or_else(|| settings["theme"].as_str())
            .unwrap_or("auto");
        ensure!(matches!(theme, "auto" | "day" | "night"), "invalid theme");
        let transitions = settings["auto_project_transitions"]
            .as_bool()
            .unwrap_or(true);
        Ok(Self {
            kind: kind.into(),
            start,
            end,
            start_us,
            end_us,
            timezone,
            today,
            now,
            exact_projects: (exact != projects).then_some(exact),
            projects,
            transitions,
            theme: theme.into(),
            label,
        })
    }
    pub fn image_projects(&self) -> &[String] {
        self.exact_projects.as_deref().unwrap_or(&self.projects)
    }

    pub fn csv_filename(&self) -> String {
        let dates = match (self.start, self.end) {
            (Some(a), Some(b)) => format!("{a}_{b}"),
            _ => "all-time".into(),
        };
        format!("codex-usage-agent-activity-{dates}.csv")
    }
}

pub fn system_timezone() -> Tz {
    std::env::var("TZ")
        .ok()
        .and_then(|s| s.parse().ok())
        .or_else(|| iana_time_zone::get_timezone().ok()?.parse().ok())
        .unwrap_or(chrono_tz::UTC)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn range(a: &str, b: &str) -> Result<Selection> {
        let now = "2026-12-18T02:00:00Z".parse()?;
        let q =
            serde_json::from_value(json!({"range":["custom"],"start_date":[a],"end_date":[b]}))?;
        Selection::parse(&q, &json!({"timezone":"America/Toronto"}), now)
    }
    #[test]
    fn exact_image_keys_are_not_language_aliases() {
        let q = serde_json::from_value(json!({"project_key":[" a "," a ","","b"]})).unwrap();
        let selection = Selection::parse(&q, &json!({"timezone":"UTC"}), Utc::now()).unwrap();
        assert_eq!(selection.projects, ["a", "b"]);
        assert_eq!(selection.image_projects(), [" a ", "b"]);
    }

    #[test]
    fn half_open() {
        for (date, hours) in [("2026-03-08", 23), ("2026-11-01", 25)] {
            let s = range(date, date).unwrap();
            assert_eq!(
                s.end_us.unwrap() - s.start_us.unwrap(),
                hours * 3_600_000_000_i64
            );
        }
    }
    #[test]
    fn local_validation() {
        assert!(range("2026-12-17", "2026-12-18").is_err());
        assert!(range("2026-2-01", "2026-02-10").is_err());
        assert!(range("2026-02-29", "2026-03-01").is_err());
        assert_eq!(
            range("2026-03-01", "2026-03-11").unwrap().label,
            "Mar 1\u{2013}11, 2026"
        );
    }
}
