use super::time::{label, observed, reading, values};
use chrono_tz::Tz;
use serde_json::Value;
use std::fmt::Write;
use usage_view::number;

fn amount(s: &str) -> String {
    let s = s.strip_prefix('-').unwrap_or(s);
    let (whole, f) = s.split_once('.').unwrap_or((s, ""));
    if whole.len() > 19 || f.len() > 18 || !s.bytes().all(|b| b == b'.' || b.is_ascii_digit()) {
        return "Unavailable".into();
    }
    let Ok(units) = whole.parse::<u128>() else {
        return "Unavailable".into();
    };
    let decimals = format!("{f:0<3}");
    if !decimals.bytes().all(|b| b.is_ascii_digit()) {
        return "Unavailable".into();
    }
    let mut cents = units * 100 + decimals[..2].parse::<u128>().unwrap();
    if cents == 0 && decimals.bytes().any(|c| c != b'0') {
        return "&lt;0.01".into();
    }
    let b = decimals.as_bytes()[2];
    if b > b'5' || (b == b'5' && (cents % 2 == 1 || decimals[3..].bytes().any(|c| c != b'0'))) {
        cents += 1;
    }
    format!("{}.{:02}", number(cents / 100), cents % 100)
}
fn unlimited(row: &Value) -> bool {
    row["unlimited"] == 1 || row["unlimited"] == true
}

pub fn heading(data: &Value, tz: Tz) -> String {
    let balance = data["balance"].as_str();
    let text = if unlimited(data) {
        "Unlimited credits".into()
    } else if let Some(v) = balance {
        format!("{} credits", amount(v))
    } else {
        return String::new();
    };
    let (status, mark) = if data["freshness"] == "fresh" {
        ("Current balance", "")
    } else {
        ("Last known balance", " · last known")
    };
    let exact = balance
        .map(|v| format!(" · Exact balance: {}", usage_view::escape(v)))
        .unwrap_or_default();
    let time = observed(&data["observed_at"], tz, false);
    format!(
        "<span class=\"allowance-credit-balance\" title=\"{status} · {time}{exact}\">{text}{mark}</span>"
    )
}
pub fn details(report: &Value, tz: Tz) -> String {
    let data = &report["status"]["credits"];
    let history = &report["credits"];
    let rows = values(&history["observations"]);
    let n = history["count"].as_u64().unwrap_or(0);
    if n == 0 && data.is_null() {
        return String::new();
    }
    let mut html = if data.is_null() {
        "<p>Credit balance unavailable.</p>".into()
    } else {
        let title = if data["freshness"] == "fresh" {
            "Current balance"
        } else {
            "Last known balance"
        };
        format!(
            "<p>Credits · {title} · {}</p>",
            reading(&data["observed_at"], tz, true)
        )
    };
    write!(html,"<details><summary>Credit balance captures</summary><p>Newest {} of {n} captures. Account-wide balance changes may include adjustments; they are separate from token-based estimated credits and banked resets.</p>",rows.len()).unwrap();
    html.push_str(r#"<div class="table-scroll" tabindex="0" role="region" aria-label="Credit balance captures"><table class="allowance-credit-observations"><thead><tr><th>Observed at</th><th class="num">Balance</th><th>Net change</th></tr></thead><tbody>"#);
    for row in rows {
        let text = if !label(&row["diagnostic"], "").is_empty() {
            "Unavailable".into()
        } else if unlimited(row) {
            "Unlimited".into()
        } else {
            row["balance"]
                .as_str()
                .map(amount)
                .unwrap_or_else(|| "Unavailable".into())
        };
        let delta = match row["change"].as_str() {
            None => "Unavailable".into(),
            Some(n) if n.bytes().all(|c| matches!(c, b'0' | b'.' | b'-')) => "No change".into(),
            Some(n) => format!(
                "{}: {}",
                if n.starts_with('-') {
                    "Decrease"
                } else {
                    "Increase"
                },
                amount(n)
            ),
        };
        write!(html,"<tr><td>{}</td><td class=\"num\" title=\"Exact balance: {}\">{text}</td><td title=\"Exact change: {}\">{delta}</td></tr>",
        reading(&row["timestamp"],tz,true),label(&row["balance"],"Unavailable"),label(&row["change"],"Unavailable")).unwrap();
    }
    html.push_str("</tbody></table></div></details>");
    html
}

#[cfg(test)]
mod tests {
    #[test]
    fn retain_decimal_precision() {
        assert_eq!(
            super::amount("901234567890123456.22500000001"),
            "901,234,567,890,123,456.23"
        );
        assert_eq!(super::amount("-0.001"), "&lt;0.01");
        assert_eq!(super::amount("14199.995"), "14,200.00");
    }
}
