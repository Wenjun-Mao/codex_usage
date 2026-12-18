use crate::calendar::{Bucket, Calendar};
use anyhow::{Result, bail, ensure};
use chrono::NaiveDate;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use usage_query::{Selection, Usage, parse_date};
use usage_view::{digest, escape, uri};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub basis: String,
    pub view: String,
    pub grain: String,
    pub overlay: String,
    pub metric: String,
    pub group: String,
    pub day: NaiveDate,
    pub project: String,
    pub detail: String,
}

impl State {
    pub fn resolve(
        s: &Selection,
        cal: &Calendar,
        data: &Usage,
        issued: Option<&Value>,
    ) -> Result<Self> {
        let Some(v) = issued else {
            return Ok(Self {
                basis: "selected".into(),
                view: "time".into(),
                grain: if matches!(s.kind.as_str(), "today" | "yesterday") {
                    "hourly"
                } else {
                    "daily"
                }
                .into(),
                overlay: "weekly".into(),
                metric: "cost".into(),
                group: "model".into(),
                day: cal.latest,
                project: String::new(),
                detail: String::new(),
            });
        };
        let state: Self = serde_json::from_value(v.clone())?;
        ensure!(
            json!(state) == *v
                && state.basis == "selected"
                && matches!(state.view.as_str(), "time" | "project")
                && matches!(state.grain.as_str(), "daily" | "hourly")
                && matches!(state.overlay.as_str(), "weekly" | "balance" | "none")
                && matches!(state.metric.as_str(), "cost" | "tokens" | "credits")
                && matches!(state.group.as_str(), "model" | "project")
                && (cal.first..=cal.last).contains(&state.day)
                && (state.project.is_empty() || data.projects.contains_key(&state.project)),
            "unsupported breakdown state"
        );
        Ok(state)
    }
    pub fn daily(&self) -> bool {
        self.grain == "daily"
    }
    pub fn validate_detail(
        &self,
        cal: &Calendar,
        buckets: &[Bucket],
        data: &Usage,
        windows: &Value,
    ) -> Result<()> {
        // Switching view, metric, stack or overlay preserves detail. It can
        // be dormant (e.g. readings under None), but must remain addressable.
        let valid = match self.detail.as_str() {
            "" => true,
            "other" => data.projects.len() > 10 && self.project.is_empty(),
            d => match d.split_once(':') {
                Some(("day", key)) => !self.daily() && parse_date(key)? == self.day,
                Some(("hour", key)) => !self.daily() && buckets.iter().any(|b| b.key == key),
                Some(("readings", key)) => {
                    let (a, b) = cal.window(self.daily(), self.day);
                    (a..=b).contains(&parse_date(key)?)
                }
                Some(("evidence", key)) => windows.get(key).is_some(),
                _ => bail!("unsupported breakdown detail"),
            },
        };
        ensure!(valid, "unavailable breakdown detail");
        Ok(())
    }
}

pub struct Navigation<'a> {
    pub state: &'a State,
    pub scope: String,
    issued: FxHashMap<State, usize>,
    actions: Vec<Value>,
}

impl<'a> Navigation<'a> {
    pub fn new(state: &'a State, context: &str) -> Self {
        Self {
            state,
            scope: digest(&json!([context, state])),
            issued: Default::default(),
            actions: vec![],
        }
    }
    pub fn finish(self, status: &Value, now: i64) -> Value {
        let elapsed = status["active_buckets"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|v| {
                v["duration_minutes"] == 10080 && v["resets_at"].as_i64().is_some_and(|r| r <= now)
            });
        let mut nav = json!({"scope":self.scope,"state":self.state,
            "evidence_state":{"probe_status":status["probe_status"],"deadline_elapsed":elapsed}});
        nav["actions"] = Value::Array(self.actions);
        nav
    }
    fn action(&mut self, target: State) -> &Value {
        let index = self.issued.entry(target).or_insert_with_key(|state| {
            self.actions.push(json!({"scope":self.scope,"state":state}));
            self.actions.len() - 1
        });
        &self.actions[*index]
    }
    pub fn audit(&mut self, key: &str) {
        self.action(State {
            detail: format!("evidence:{key}"),
            ..self.state.clone()
        });
    }
    pub fn href(&mut self, target: State) -> String {
        uri("navigateBreakdown", self.action(target))
    }
    pub fn link(&mut self, label: &str, target: State) -> String {
        let active = if target == *self.state {
            " aria-current=\"true\""
        } else {
            ""
        };
        format!(
            r#"<a href="{}"{active}>{}</a>"#,
            self.href(target),
            escape(label)
        )
    }
    pub fn project(&mut self, key: &str, label: &str) -> String {
        self.link(
            label,
            State {
                view: "time".into(),
                project: key.into(),
                detail: String::new(),
                ..self.state.clone()
            },
        )
    }
    pub fn controls(&mut self) -> String {
        let mut groups: &[(&str, &[(&str, &str)])] = &[
            ("view", &[("time", "Time"), ("project", "Projects")]),
            (
                "metric",
                &[
                    ("tokens", "Tokens"),
                    ("cost", "API cost"),
                    ("credits", "Estimated credits"),
                ],
            ),
            ("grain", &[("daily", "Daily"), ("hourly", "Hourly")]),
            ("group", &[("model", "Model"), ("project", "Project")]),
            (
                "overlay",
                &[
                    ("weekly", "Weekly allowance"),
                    ("balance", "Credit balance"),
                    ("none", "None"),
                ],
            ),
        ];
        if self.state.view != "time" {
            groups = &groups[..2];
        }
        let mut out =
            String::from(r#"<nav class="ub-controls" aria-label="Usage breakdown controls">"#);
        for &(field, options) in groups {
            if field == "overlay" {
                let label = options
                    .iter()
                    .find(|(id, _)| *id == self.state.overlay)
                    .unwrap()
                    .1;
                out += &format!(
                    r#"<details class="ub-window-picker"><summary>{label}</summary><div>"#
                );
            } else {
                out += r#"<span class="ub-segment">"#;
            }
            for &(value, label) in options {
                let mut state = self.state.clone();
                match field {
                    "view" => state.view = value.into(),
                    "metric" => state.metric = value.into(),
                    "grain" => {
                        state.grain = value.into();
                        state.detail.clear();
                    }
                    "group" => state.group = value.into(),
                    _ => state.overlay = value.into(),
                }
                out += &self.link(label, state);
            }
            out += if field == "overlay" {
                "</div></details>"
            } else {
                "</span>"
            };
        }
        out + "</nav>"
    }
}
