mod common;
use anyhow::Result;
use common::*;
use serde_json::json;
use std::collections::HashSet;
use usage_view::{digest, uri};

#[test]
fn fold_distinct_exact_values_and_actions() -> Result<()> {
    ledger(|db| {
        event(db, 1, "2026-11-01T05:59:59.999999Z", 1, 1234)?;
        event(db, 1, "2026-11-01T06:00:00Z", 2, 45)?;
        event(db, 2, "2026-11-01T06:01:00Z", 3, 67)?;
        let s = select(json!({"range":["today"]}))?;
        let (html, nav) = show(db, &s, None)?;
        assert_eq!(
            nav["state"],
            json!({"basis":"selected","day":"2026-11-01","project":"","detail":"","grain":"hourly","group":"model","view":"time","metric":"cost","overlay":"weekly"})
        );
        assert_eq!(nav["scope"], digest(&json!(["fixture", nav["state"]])));
        assert_eq!(
            nav["evidence_state"],
            json!({"probe_status":"unavailable","deadline_elapsed":false})
        );
        assert_eq!(
            html.matches("class=\"ub-hover-target\" tabindex=\"0\"")
                .count(),
            25
        );
        assert_eq!(
            html.matches("class=\"ub-hover-hit\" title=\"\"").count(),
            25
        );
        assert_eq!(html.matches("role=\"tooltip\"").count(), 25);
        for expected in [
            "2026-11-01 01:00:00 -0400",
            "2026-11-01 01:00:00 -0500",
            "UTC-04:00",
            "UTC-05:00",
            "24:00 EST",
            "45 unknown-price tokens",
            "67 API-excluded review tokens",
            "unknown&lt;model&gt;",
            "Project &lt;1&gt;",
            "No captured local usage",
            "Unknown or API-excluded values; not zero",
        ] {
            assert!(html.contains(expected), "missing {expected}");
        }
        assert!(!html.contains("<script") && !html.contains("<model>"));
        let mut links = HashSet::new();
        for a in nav["actions"].as_array().unwrap() {
            assert_eq!(a["scope"], nav["scope"]);
            assert!(links.insert(uri("navigateBreakdown", a)));
        }
        let issued: HashSet<_> = html
            .split("href=\"")
            .skip(1)
            .map(|s| s.split('"').next().unwrap().to_owned())
            .collect();
        assert_eq!(links, issued);
        for (h, token, absent) in [
            ("05", "1,234", "<td>45</td>"),
            ("06", "45", "<td>1,234</td>"),
        ] {
            let key = format!("2026-11-01T{h}:00:00+00:00");
            let state = action(&nav, json!({"detail":format!("hour:{key}")}));
            let (detail, next) = show(db, &s, Some(&state))?;
            assert_ne!(next["scope"], nav["scope"]);
            let table = detail
                .split("Exact detail · ")
                .nth(1)
                .unwrap()
                .split("</table>")
                .next()
                .unwrap();
            assert!(table.contains(&format!("<td>{token}</td>")) && !table.contains(absent));
        }
        Ok(())
    })
}

#[test]
fn validates_whole_state_and_window() -> Result<()> {
    ledger(|db| {
        let s = select(json!({"range":["30d"]}))?;
        let (html, nav) = show(db, &s, None)?;
        assert_eq!(html.matches("class=\"ub-hover-target\"").count(), 30);
        let drill = action(
            &nav,
            json!({"day":"2026-10-20","grain":"hourly","detail":"day:2026-10-20"}),
        );
        let (html, hours) = show(db, &s, Some(&drill))?;
        assert!(html.contains("Hourly: 2026-10-14 to 2026-10-20"));
        assert_eq!(html.matches("class=\"ub-hover-target\"").count(), 168);
        for date in ["2026-10-13", "2026-10-27", "2026-11-01"] {
            action(&hours, json!({"day":date,"detail":""}));
        }
        let back = action(&hours, json!({"grain":"daily","detail":""}));
        assert_eq!(
            show(db, &s, Some(&back))?
                .0
                .matches("class=\"ub-hover-target\"")
                .count(),
            30
        );
        for (field, value) in [
            ("grain", "monthly"),
            ("day", "2026-10-2"),
            ("day", "2026-10-02"),
            ("basis", "cycle"),
            ("project", "p01"),
            ("extra", ""),
            ("detail", "other"),
            ("detail", "day:2026-10-15"),
            ("detail", "readings:2026-10-21"),
            ("detail", "hour:2026-10-19T04:00:00Z"),
            ("detail", "evidence:window:bad"),
        ] {
            let mut invalid = drill.clone();
            invalid[field] = json!(value);
            assert!(show(db, &s, Some(&invalid)).is_err(), "accepted {invalid}");
        }
        Ok(())
    })
}

#[test]
fn rank_other_drill_and_overlay_preservation() -> Result<()> {
    ledger(|db| {
        for id in 1..=13 {
            event(db, id, "2026-11-01T06:01:00Z", 1, id * 100)?;
        }
        let s = select(json!({"range":["7d"]}))?;
        let (_, nav) = show(db, &s, None)?;
        let tokens = action(&nav, json!({"metric":"tokens"}));
        let (_, nav) = show(db, &s, Some(&tokens))?;
        let grouped = action(&nav, json!({"group":"project"}));
        let (html, group_nav) = show(db, &s, Some(&grouped))?;
        let legend = html
            .split("<div class=\"ub-legend\">")
            .nth(1)
            .unwrap()
            .split("</div>")
            .next()
            .unwrap();
        assert_eq!(legend.matches("<span>").count(), 11);
        assert!(html.contains("Other: 600 tokens") && html.contains("Total 9.1 K tokens"));
        let hourly = action(&group_nav, json!({"grain":"hourly"}));
        let (hourly_html, _) = show(db, &s, Some(&hourly))?;
        assert!(hourly_html.contains(legend) && hourly_html.contains("Other: 600 tokens"));
        let projects = action(&nav, json!({"view":"project"}));
        let (html, nav) = show(db, &s, Some(&projects))?;
        assert!(!html.contains("<svg") && !html.contains("ub-right-axis"));
        assert_eq!(html.matches("class=\"ub-rank\"").count(), 11);
        assert!(html.contains("<strong title=\"600.00\">600</strong>"));
        let other = action(&nav, json!({"detail":"other"}));
        let (html, nav) = show(db, &s, Some(&other))?;
        let other = html
            .split("Other · every retained project")
            .nth(1)
            .unwrap()
            .split("</table>")
            .next()
            .unwrap();
        assert_eq!(other.matches("<tr><td>").count(), 3);
        let project = action(&nav, json!({"project":"p02","detail":"","view":"time"}));
        let (html, nav) = show(db, &s, Some(&project))?;
        assert!(html.contains("Usage detail: Project &lt;2&gt; · overlay remains account-wide"));
        assert!(html.contains("Total 200 tokens"));
        assert_eq!(nav["state"]["overlay"], "weekly");
        let none = action(&nav, json!({"overlay":"none"}));
        let (html, _) = show(db, &s, Some(&none))?;
        assert!(
            !html.contains("ub-right-axis")
                && !html.contains("Exact account readings by local day")
        );
        Ok(())
    })
}
