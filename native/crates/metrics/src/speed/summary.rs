use super::{marks, query::Data, query::Stats};
use std::{collections::BTreeMap, fmt::Write};
use usage_view::{escape, model_order, number};

pub(super) fn median(stats: &Stats, unit: &str) -> String {
    let title = escape(&marks::detail(stats)).replace('\n', "&#10;");
    let small = if stats.small() {
        r#" <small class="speed-small">Small sample</small>"#
    } else {
        ""
    };
    format!(
        r#"<span title="{title}">{:.1}{unit}</span>{small}"#,
        stats.median
    )
}

// Keep the union local to the web summary: untimed usage is not a series
// and must never acquire a chart legend, a plotted point or a median.
pub(super) fn selected<'a>(data: &Data, usage_models: impl IntoIterator<Item = &'a str>) -> String {
    let mut models = BTreeMap::new();
    for name in usage_models {
        models.insert(name, None);
    }
    for (name, series) in &data.models {
        models.insert(name.as_str(), Some(series));
    }
    let mut models = models.into_iter().collect::<Vec<_>>();
    models.sort_by_cached_key(|(name, _)| model_order(name));
    let mut html = String::from(concat!(
        r#"<div class="speed-range-summary"><h3>Selected-range median</h3>"#,
        r#"<p class="muted">Machine, project and date filters apply. "#,
        "Paging the hourly chart leaves this summary unchanged.</p>",
    ));
    if models.is_empty() {
        return html + "<p>No eligible timing in the selected range.</p></div>";
    }
    html.push_str("<ul>");
    for (name, series) in models {
        write!(html, "<li><strong>{}</strong> \u{b7} ", escape(name)).unwrap();
        if let Some(series) = series {
            let noun = if series.count == 1 {
                "response"
            } else {
                "responses"
            };
            write!(html, "{} eligible {noun} \u{b7} ", number(series.count)).unwrap();
            if let Some(stats) = &series.summary {
                html.push_str(&median(stats, " tok/s"));
            } else {
                html.push_str("median requires five");
            }
        } else {
            html.push_str("No eligible timing");
        }
        html.push_str("</li>");
    }
    html + "</ul></div>"
}
