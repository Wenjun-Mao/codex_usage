use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::io::Read;
use usage_query::{Query, first};

const LIMIT: u64 = 256 * 1024;

#[derive(Deserialize, Debug)]
pub struct Request {
    pub generation: String,
    #[serde(flatten)]
    pub operation: Operation,
}

#[derive(Deserialize, Debug)]
#[serde(tag = "operation", rename_all = "kebab-case")]
pub enum Operation {
    Backup { prior: Option<Value> },
    CaptureReceipt,
    Query { path: String },
}

impl Request {
    pub fn read(input: impl Read) -> Result<Self> {
        let mut data = vec![];
        input.take(LIMIT + 1).read_to_end(&mut data)?;
        ensure!(data.len() as u64 <= LIMIT, "oversized review request");
        Ok(serde_json::from_slice(&data)?)
    }
}

#[derive(Debug)]
pub enum Route {
    Status,
    Projects,
    Report(Query),
    Shared(Query),
}

impl Route {
    pub fn parse(path: &str, combined: bool) -> Result<Self> {
        let path = path.split('#').next().unwrap_or_default();
        let (route, fields) = path.split_once('?').unwrap_or((path, ""));
        let shared = match route {
            "/v1/status" => return Ok(Self::Status),
            "/v1/projects" => return Ok(Self::Projects),
            "/v1/report" => false,
            "/v1/shared-allowance" if combined => true,
            _ => bail!("unsupported review query"),
        };
        ensure!(
            fields.split('&').take(1025).count() <= 1024,
            "too many query fields"
        );
        let mut query = Query::new();
        // Match parse_qs: skip blanks, first nonblank scalar wins. Never pass
        // arbitrary options (especially timezone/theme) through to the renderer.
        for (key, value) in url::form_urlencoded::parse(fields.as_bytes()) {
            if value.is_empty() {
                continue;
            }
            match key.as_ref() {
                "allowance_history" | "allowance_action" => (),
                _ if shared => continue,
                "range" | "start_date" | "end_date" | "project_key" | "speed_granularity"
                | "speed_window_start" | "speed_window_scope" | "breakdown_action" => (),
                _ => continue,
            }
            let multi = key == "project_key";
            let values = query.entry(key.into_owned()).or_default();
            if multi || values.is_empty() {
                values.push(value.into_owned());
            }
        }
        query
            .entry("allowance_history".into())
            .or_insert_with(|| vec!["deferred".into()]);
        if shared {
            ensure!(
                match first(&query, "allowance_history") {
                    Some("requested") => true,
                    Some("deferred") => !query.contains_key("allowance_action"),
                    _ => false,
                },
                "unsupported shared allowance request"
            );
            Ok(Self::Shared(query))
        } else {
            query
                .entry("range".into())
                .or_insert_with(|| vec!["30d".into()]);
            Ok(Self::Report(query))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn operations_and_bounds() -> Result<()> {
        let body = br#"{"generation":"id","operation":"capture-receipt"}"#;
        assert!(matches!(
            Request::read(&body[..])?.operation,
            Operation::CaptureReceipt
        ));
        let mut data = body.to_vec();
        data.resize(LIMIT as usize, b' ');
        Request::read(&data[..])?;
        data.push(b' ');
        assert!(Request::read(&data[..]).is_err());
        for body in [
            r#"{"generation":"id","operation":"query"}"#,
            r#"{"generation":"id","operation":"update"}"#,
            r#"{"generation":"id","operation":"backup","operation":"query","path":"x"}"#,
        ] {
            assert!(Request::read(body.as_bytes()).is_err());
        }
        Ok(())
    }

    #[test]
    fn report_query_contract() -> Result<()> {
        let Route::Report(q) = Route::parse(
            concat!(
                "/v1/report?range=&range=custom&range=all&start_date=2026-01-01&end_date=2026-01-02",
                "&project_key=A+B&project_key=&project_key=%E7%94%B2%2B%26&timezone=UTC&theme=night",
                "&speed_granularity=day&speed_window_scope=abc&speed_window_start=5&breakdown_action=%7B%7D#ignored"
            ),
            false,
        )?
        else {
            panic!()
        };
        assert_eq!(
            json!(q),
            json!({"range":["custom"],"start_date":["2026-01-01"],"end_date":["2026-01-02"],
            "project_key":["A B","\u{7532}+&"],"speed_granularity":["day"],"speed_window_scope":["abc"],
            "speed_window_start":["5"],"breakdown_action":["{}"],"allowance_history":["deferred"]})
        );
        assert!(Route::parse(&format!("/v1/report?{}", "&".repeat(1024)), false).is_err());
        assert!(Route::parse("https://example.invalid/v1/report", false).is_err());
        assert!(Route::parse("/v1/capture", true).is_err());
        Ok(())
    }

    #[test]
    fn account_scope_has_no_ui_filters() -> Result<()> {
        let path = "/v1/shared-allowance?project_key=x&range=today&breakdown_action=x";
        assert!(Route::parse(path, false).is_err());
        let Route::Shared(q) = Route::parse(path, true)? else {
            panic!()
        };
        assert_eq!(json!(q), json!({"allowance_history":["deferred"]}));
        assert!(Route::parse("/v1/shared-allowance?allowance_history=eager", true).is_err());
        assert!(Route::parse("/v1/shared-allowance?allowance_action=x", true).is_err());
        Ok(())
    }
}
