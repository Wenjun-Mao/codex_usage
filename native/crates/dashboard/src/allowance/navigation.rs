use super::time::values;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use usage_view::{digest, escape, uri};

pub const PERIOD: usize = 12;
pub const FIT: usize = 12;
pub const CAPTURE: usize = 100;

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub period_page: usize,
    pub uncertain_page: usize,
    pub kind: String,
    pub index: i32,
    pub fit_page: usize,
    pub capture_page: usize,
    pub capture_order: String,
}
impl Default for State {
    fn default() -> Self {
        Self {
            period_page: 0,
            uncertain_page: 0,
            kind: String::new(),
            index: -1,
            fit_page: 0,
            capture_page: 0,
            capture_order: "newest".into(),
        }
    }
}
impl State {
    pub fn input(v: Option<&Value>) -> Result<Self> {
        let Some(v) = v else {
            return Ok(Self::default());
        };
        let s: Self = serde_json::from_value(v.clone())?;
        ensure!(
            [s.period_page, s.uncertain_page, s.fit_page, s.capture_page]
                .iter()
                .all(|&n| n <= i32::MAX as usize),
            "invalid page"
        );
        ensure!(
            matches!(s.capture_order.as_str(), "oldest" | "newest"),
            "invalid order"
        );
        ensure!(
            match s.kind.as_str() {
                "" | "cross" => s.index == -1,
                "periods" => s.index >= 0 && s.index as usize / PERIOD == s.period_page,
                "uncertain" => s.index >= 0 && s.index as usize / PERIOD == s.uncertain_page,
                _ => false,
            },
            "invalid history owner"
        );
        Ok(s)
    }
    fn target(&self, kind: &str, index: i32) -> Self {
        Self {
            kind: kind.into(),
            index,
            period_page: self.period_page,
            uncertain_page: self.uncertain_page,
            ..Default::default()
        }
    }
    pub fn owner<'a>(&self, history: &'a Value) -> &'a Value {
        match self.kind.as_str() {
            "periods" | "uncertain" => &history[&self.kind][self.index as usize],
            _ => &Value::Null,
        }
    }
    pub fn fits<'a>(&self, h: &'a Value) -> &'a [Value] {
        if self.kind == "cross" {
            values(&h["cross_boundary_fit_indices"])
        } else {
            values(&self.owner(h)["fit_indices"])
        }
    }
    pub fn toggle(&self) -> Self {
        let order = if self.capture_order == "newest" {
            "oldest"
        } else {
            "newest"
        };
        Self {
            capture_order: order.into(),
            capture_page: 0,
            ..self.clone()
        }
    }
    fn page(&self, key: &str, value: usize) -> Self {
        let mut target = self.clone();
        match key {
            "period_page" => {
                target = self.target("", -1);
                target.period_page = value;
            }
            "uncertain_page" => {
                target = self.target("", -1);
                target.uncertain_page = value;
            }
            "fit_page" => target.fit_page = value,
            "capture_page" => target.capture_page = value,
            _ => unreachable!(),
        }
        target
    }
}
pub fn count(owner: &Value) -> usize {
    owner["capture_indices"]["size"]
        .as_u64()
        .unwrap_or_default() as usize
}

pub struct Navigation {
    pub state: State,
    pub payload: Value,
}

impl Navigation {
    pub fn new(context: &str, state: State, history: Option<&Value>) -> Result<Self> {
        let scope = if history.is_none() {
            digest(&json!([context, "deferred-history-1"]))
        } else {
            digest(&json!([context, state]))
        };
        let mut payload =
            json!({"scope":scope,"state":state,"actions":[{"scope":scope,"state":state}]});
        if let Some(h) = history {
            let mut issue = |s: State| {
                let action = json!({"scope":scope,"state":s});
                let actions = payload["actions"].as_array_mut().unwrap();
                if !actions.contains(&action) {
                    actions.push(action);
                }
            };
            let mut pages =
                |field: &str, page: usize, n: usize, size: usize, kind: &str| -> Result<()> {
                    let last = n.saturating_sub(1) / size;
                    ensure!(page <= last, "page outside history");
                    if page > 0 {
                        issue(state.page(field, page - 1));
                    }
                    if page < last {
                        issue(state.page(field, page + 1));
                    }
                    if !kind.is_empty() {
                        for i in page * size..n.min((page + 1) * size) {
                            issue(state.target(kind, i as i32));
                        }
                    }
                    Ok(())
                };
            pages(
                "period_page",
                state.period_page,
                values(&h["periods"]).len(),
                PERIOD,
                "periods",
            )?;
            pages(
                "uncertain_page",
                state.uncertain_page,
                values(&h["uncertain"]).len(),
                PERIOD,
                "uncertain",
            )?;
            let owner = state.owner(h);
            ensure!(
                state.index < 0 || !owner.is_null(),
                "history owner unavailable"
            );
            pages(
                "capture_page",
                state.capture_page,
                count(owner),
                CAPTURE,
                "",
            )?;
            pages("fit_page", state.fit_page, state.fits(h).len(), FIT, "")?;
            if !values(&h["cross_boundary_fit_indices"]).is_empty() {
                issue(state.target("cross", -1));
            } else {
                ensure!(state.kind != "cross", "no cross-boundary fits");
            }
            if count(owner) > 0 {
                issue(state.toggle());
            }
        } else {
            ensure!(state == State::default(), "cannot defer selected history");
            payload["deferred"] = json!(true);
        }
        Ok(Self { state, payload })
    }
    pub fn link(&self, state: &State, text: &str) -> String {
        let state = json!(state);
        if let Some(action) = values(&self.payload["actions"])
            .iter()
            .find(|a| a["state"] == state)
        {
            format!(
                "<a href=\"{}\">{}</a>",
                uri("navigateAllowanceHistory", action),
                escape(text)
            )
        } else {
            String::new()
        }
    }
    pub fn detail(&self, kind: &str, i: i32, label: &str) -> String {
        self.link(&self.state.target(kind, i), label)
    }
    pub fn paging(&self, key: &str, n: usize, size: usize, label: &str) -> String {
        let page = self.payload["state"][key].as_u64().unwrap() as usize;
        let count = n.div_ceil(size).max(1);
        let (prev, next) = if key == "capture_page" && self.state.capture_order == "oldest" {
            ("Earlier", "Later")
        } else {
            ("Newer", "Older")
        };
        let mut html = format!(
            "<nav class=\"allowance-history-nav\" aria-label=\"{label} pages\"><span>Page {} of {count}</span>",
            page + 1
        );
        if page > 0 {
            html.push_str(&self.link(&self.state.page(key, page - 1), &format!("{prev} {label}")));
        }
        if page + 1 < count {
            html.push_str(&self.link(&self.state.page(key, page + 1), &format!("{next} {label}")));
        }
        html.push_str("</nav>");
        html
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_issue_owned_pages() {
        let h = json!({"periods":vec![json!({"capture_indices":{"size":101}});13]});
        let nav = Navigation::new("x", State::default(), Some(&h)).unwrap();
        assert!(nav.detail("periods", 12, "Details").is_empty());
        assert!(!nav.detail("periods", 11, "Details").is_empty());
        let mut state = nav.state.target("periods", 0);
        state.capture_page = 1;
        let n = Navigation::new("x", state.clone(), Some(&h)).unwrap();
        assert!(
            n.paging("capture_page", 101, 100, "captures")
                .contains("Newer captures")
        );
        state.capture_page = 2;
        assert!(Navigation::new("x", state, Some(&h)).is_err());
    }
}
