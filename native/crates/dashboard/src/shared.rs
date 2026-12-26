use super::{
    Dashboard, allowance,
    receipts::{self, Identity, Kind, Publication},
    status,
};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::path::Path;
use usage_account::Snapshot;
use usage_agent::ApiError;
use usage_query::{Query, Selection, midnight};

fn seconds(t: DateTime<Utc>) -> f64 {
    t.timestamp_micros() as f64 / 1e6
}
fn stale(v: &Value) -> Result<f64> {
    Ok(seconds(
        v.as_str()
            .context("invalid observation timestamp")?
            .parse()?,
    ) + 3600.)
}

pub(super) fn deadline(data: &Value, s: &Selection) -> Result<f64> {
    let now = seconds(s.now);
    let mut until = seconds(midnight(
        s.timezone,
        s.today.succ_opt().context("invalid day")?,
    )?);
    let a = &data["status"];
    if matches!(a["probe_status"].as_str(), Some("fresh" | "partial")) {
        until = until.min(stale(&a["last_observed_at"])?);
        for row in data["paces"].as_array().into_iter().flatten() {
            for item in row.as_array().into_iter().flatten() {
                let candidates = [
                    item["anchor"].as_f64().map(|v| v + 1800.),
                    item["reset"].as_f64(),
                    item["exhaustion"].as_f64(),
                ];
                for at in candidates.into_iter().flatten().filter(|v| *v > now) {
                    until = until.min(at);
                }
            }
        }
    }
    if a["credits"]["freshness"] == "fresh" {
        until = until.min(stale(&a["credits"]["observed_at"])?);
    }
    Ok(until)
}

impl Dashboard {
    /// Only the shared account view is read. Machine filters remain owned by
    /// the host; receipt validation is against the combined ledger.
    pub fn shared_allowance(
        &mut self,
        path: &Path,
        mode: &str,
        action: Option<&str>,
        now: DateTime<Utc>,
    ) -> Result<Value> {
        if !matches!(mode, "deferred" | "requested") || (action.is_some() && mode != "requested") {
            return Err(ApiError::bad_request("Invalid shared allowance request").into());
        }
        let mut q = Query::from([("range".into(), vec!["all".into()])]);
        if let Some(action) = action {
            q.insert("allowance_action".into(), vec![action.into()]);
        }
        let s = Selection::parse(
            &q,
            &json!({"timezone":"America/Toronto","theme":"auto"}),
            now,
        )?;
        let db = usage_ledger::open_reader(path)?;
        let tx = db.unchecked_transaction()?;
        let view = status(&tx, now)?;
        let id = Identity::new(&tx, &view, &s)?;
        let state = receipts::state(&tx, Kind::Allowance, &q, &id, mode)?;
        let snap = Snapshot {
            connection: &tx,
            file_id: &id.file,
            revision: id.revision,
            complete: view["coverage"]["complete"] == true,
            now: now.timestamp(),
        };
        let (html, nav, until) = self.engine.visit(snap, |account| {
            let (html, nav) = allowance::panel(
                account,
                &s,
                &id.selected,
                state.as_ref(),
                mode,
                allowance::Layout::Shared,
            )?;
            Ok((html, nav, deadline(account.report(), &s)?))
        })?;
        tx.commit()?;
        drop(db);
        receipts::publish(
            path,
            &id,
            &[Publication::prepare(Kind::Allowance, &nav, &id)?],
        )?;
        let mut reply = json!({"html":html,"presentationUntil":until});
        reply["navigation"] = nav;
        if mode == "deferred" {
            let from = seconds(now);
            reply["reuse"] = json!({"from":from,"until":(from+300.).min(until)});
        }
        Ok(reply)
    }
}
