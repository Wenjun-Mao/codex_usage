use super::{
    navigation::{CAPTURE, FIT, Navigation, count},
    time::{at, label, observed, reset_label, series, utc, values},
};
use anyhow::{Context, Result};
use chrono_tz::Tz;
use serde_json::Value;
use std::fmt::Write;
use usage_view::{decimal, escape, money};

pub fn currency(v: &Value) -> String {
    v.as_f64()
        .map(|n| escape(&money(n)))
        .unwrap_or_else(|| "Insufficient data".into())
}
fn amount(v: &Value) -> String {
    v.as_f64()
        .map(|n| escape(&decimal(n, 2, true)))
        .unwrap_or_else(|| "Unavailable".into())
}
fn exact(v: &Value) -> String {
    if v.is_null() {
        "Unavailable".into()
    } else if let Some(s) = v.as_str() {
        escape(s)
    } else {
        escape(&v.to_string())
    }
}
fn point<'a>(h: &'a Value, o: &Value, i: usize) -> Result<&'a Value> {
    let id = o["capture_indices"]["values"][i.to_string()]
        .as_u64()
        .context("missing observation index")?;
    h["captures"]
        .get(id.to_string())
        .context("missing observation")
}
pub fn dates(h: &Value, o: &Value, tz: Tz) -> Result<String> {
    let n = count(o);
    let date = |i| {
        at(&point(h, o, i)?["timestamp"], tz)
            .map(|d| d.date_naive())
            .context("invalid observation")
    };
    Ok(format!(
        "Observed {} to {}",
        date(0)?,
        date(n.saturating_sub(1))?
    ))
}
fn boundaries(o: &Value, tz: Tz) -> String {
    let mut rows = String::new();
    for (key, name) in [
        ("reset_opening", "Opening reset"),
        ("reset_closure", "Closing reset"),
    ] {
        let b = &o[key];
        if b.is_null() {
            continue;
        }
        let first = reset_label(&b["earliest"], tz);
        let last = reset_label(&b["latest"], tz);
        let stamp = if last == first {
            last
        } else {
            format!("after {first}, by {last}")
        };
        write!(rows, "{name}: {stamp} ({}). ", label(&b["kind"], "")).unwrap();
    }
    if o["reset_opening"].is_null() {
        rows.push_str("Actual start not established.");
    }
    let mut result = format!(
        "<p>{}</p><p>Boundary: {} · End: {}.</p>",
        rows.trim_end(),
        label(&o["boundary"], ""),
        label(&o["ended_by"], "not observed")
    );
    let reasons = values(&o["evidence_reasons"])
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    if !reasons.is_empty() {
        write!(result, "<p>Evidence: {}</p>", escape(&reasons.join("; "))).unwrap();
    }
    result
}

fn observation(row: &Value, tz: Tz) -> String {
    let stamp = observed(&row["timestamp"], tz, true);
    let reset = if row["resets_at"].is_null() {
        "<td>Unavailable</td>".into()
    } else {
        format!(
            "<td title=\"Unix seconds: {}\">{}</td>",
            exact(&row["resets_at"]),
            observed(&row["resets_at"], tz, false)
        )
    };
    let title = utc(&row["timestamp"])
        .map(|x| format!(" title=\"UTC: {x}\""))
        .unwrap_or_default();
    format!(
        "<tr><td{title}>{stamp}</td><td>{}%</td><td>{} · {}</td>{reset}<td>{}</td><td>{}</td><td>{}</td></tr>",
        row["used_percent"]
            .as_f64()
            .map(super::meter_value)
            .unwrap_or_else(|| "Unavailable".into()),
        label(&row["slot"], ""),
        label(&row["provenance"], "Unknown source"),
        label(&row["plan"], "Unknown plan"),
        exact(&row["duration_minutes"]),
        exact(&row["reset_credits"])
    )
}

fn captures(h: &Value, owner: &Value, nav: &Navigation, tz: Tz) -> Result<String> {
    let n = count(owner);
    if n == 0 {
        return Ok(String::new());
    }
    let state = &nav.state;
    let (order, other) = if state.capture_order == "oldest" {
        ("Oldest", "Newest")
    } else {
        ("Newest", "Oldest")
    };
    let toggle = nav.link(&state.toggle(), &format!("{other} first"));
    let start = state.capture_page * CAPTURE;
    let end = n.min(start + CAPTURE);
    let pages = nav.paging("capture_page", n, CAPTURE, "captures");
    let mut html = format!(
        "<p>{} of {n} exact captures · {order} first · {toggle}</p>{pages}",
        end - start
    );
    html.push_str(r#"<div class="table-scroll" tabindex="0" role="region" aria-label="Quota observations"><table class="allowance-observations"><thead><tr><th>Observed at</th><th>Used</th><th title="Live probe: quota reading queried during collector capture. Task snapshot: task-reported quota reading; concurrent tasks may report slightly different values. Recovered task snapshot: historical reading recovered from bounded log sampling.">Slot · Source</th><th>Reset</th><th>Plan</th><th>Duration (min)</th><th>Reset credits</th></tr></thead><tbody>"#);
    for i in start..end {
        let index = if order == "Newest" { n - 1 - i } else { i };
        html.push_str(&observation(point(h, owner, index)?, tz));
    }
    html.push_str("</tbody></table></div>");
    Ok(html)
}

fn fits(data: &Value, tz: Tz, nav: &Navigation) -> Result<String> {
    let ids = nav.state.fits(&data["reset_history"]);
    let mut html = format!(
        "<p>{} independent fits · Newest first</p>{}",
        ids.len(),
        nav.paging("fit_page", ids.len(), FIT, "fits")
    );
    for id in ids.iter().rev().skip(nav.state.fit_page * FIT).take(FIT) {
        let i = id.as_u64().context("invalid fit")? as usize;
        let w = data["windows"].get(i).context("missing window")?;
        let estimate = &w["estimate"];
        let mut s = format!(
            "<details class=\"allowance-fit\"><summary>Fit {} · {} · {}</summary>",
            i + 1,
            label(&estimate["confidence"], ""),
            currency(&estimate["value"])
        );
        write!(s,"<p>Observed {} to {} · {}</p><p>{} percentage points · {} bins · local cost span {}</p>",
        observed(&w["start"],tz,true),observed(&w["end"],tz,true),label(&w["closure"],""),amount(&estimate["span"]),exact(&estimate["bins"]),currency(&estimate["cost_span"])).unwrap();
        write!(s,"<p>R² {:.3} · sensitivity P90/P10 {} · {} meter corrections · {} fit-window captures · {} excluded from first reported-full onward.</p>",
        estimate["r_squared"].as_f64().unwrap_or_default(),amount(&estimate["sensitivity_ratio"]),exact(&w["corrections"]),exact(&data["sizes"][i]),w["excluded_observations"].as_i64().unwrap_or(0)).unwrap();
        write!(
            s,
            "<p>{} · {}</p></details>",
            if w["fully_priced"] == false {
                "Unpriced usage: monetary estimate unavailable"
            } else {
                "100% priced"
            },
            if w["coverage_complete"] == false {
                "Partial local ledger"
            } else {
                "Complete local ledger"
            }
        )
        .unwrap();
        html.push_str(&s);
    }
    Ok(html)
}

pub fn details(data: &Value, tz: Tz, nav: &Navigation) -> Result<String> {
    let h = &data["reset_history"];
    let owner = nav.state.owner(h);
    let heading = match nav.state.kind.as_str() {
        "" => return Ok(String::new()),
        "cross" => "Uncertain / cross-boundary fits".into(),
        _ => format!("{} · {}", series(owner), dates(h, owner, tz)?),
    };
    let mut s = format!("<div class=\"allowance-history-inspection\"><h4>{heading}</h4>");
    if !owner.is_null() {
        s.push_str(&boundaries(owner, tz));
        s.push_str(&captures(h, owner, nav, tz)?);
    }
    s.push_str(&fits(data, tz, nav)?);
    s.push_str("</div>");
    Ok(s)
}
