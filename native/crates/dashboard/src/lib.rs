//! Native script-free dashboard. Every report derives from one pinned transaction.
mod allowance;
mod comparison;
mod coverage;
mod economics;
mod material;
mod prepared;
mod receipts;
mod shared;
mod styles;
mod summary;
mod tables;
mod temporal;
pub use allowance::render as render_allowance;
pub use styles::CSS;
mod status;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use material::Material;
use receipts::{Identity, Kind, Publication};
use serde_json::{Value, json};
pub use status::{presentation_scope, projects, status};
use std::{path::Path, time::Instant};
use usage_account::{Engine, Snapshot};
use usage_agent::ApiError;
use usage_query::{Query, Selection, first};
use usage_view::digest;

#[derive(PartialEq)]
enum Delivery {
    ReadOnly,
    Interactive,
    Worker,
}

// A web worker can persist a prepared view. Interactive history can
// persist bounded support evidence. Both share the issuance fence.
enum Attachment {
    Web(prepared::Entry),
    Diagnostics(usage_account::diagnostics::Projection),
}

#[derive(Default)]
pub struct Dashboard {
    engine: Engine,
    last: Option<Material>,
}

impl Dashboard {
    /// An interactive report issues commands for the selected evidence.
    pub fn report(
        &mut self,
        path: &Path,
        settings: &Value,
        query: &Query,
        now: DateTime<Utc>,
    ) -> Result<Value> {
        self.render(path, settings, query, now, Delivery::Interactive)
    }

    /// A standalone export never upgrades or writes the source ledger.
    pub fn read_only(
        &mut self,
        path: &Path,
        settings: &Value,
        query: &Query,
        now: DateTime<Utc>,
    ) -> Result<Value> {
        self.render(path, settings, query, now, Delivery::ReadOnly)
    }

    /// Reuse a bounded prepared view across one-shot web worker processes.
    pub fn web_report(
        &mut self,
        path: &Path,
        settings: &Value,
        query: &Query,
        now: DateTime<Utc>,
    ) -> Result<Value> {
        self.render(path, settings, query, now, Delivery::Worker)
    }

    fn render(
        &mut self,
        path: &Path,
        settings: &Value,
        query: &Query,
        now: DateTime<Utc>,
        delivery: Delivery,
    ) -> Result<Value> {
        let started = Instant::now();
        let mode = first(query, "allowance_history").unwrap_or("eager");
        if !matches!(mode, "eager" | "requested" | "deferred") {
            return Err(ApiError::bad_request("Unsupported allowance history mode").into());
        }
        let selected = Selection::parse(query, settings, now)
            .map_err(|_| ApiError::bad_request("Invalid report selection"))?;
        let db = usage_ledger::open_reader(path)?;
        let tx = db.unchecked_transaction()?;
        let current = status(&tx, now)?;
        let id = Identity::new(&tx, &current, &selected)?;
        let report_scope = presentation_scope(&selected, &id.token)?;
        let detail = receipts::state(&tx, Kind::BreakDown, query, &id, mode)?;
        let page = receipts::state(&tx, Kind::Allowance, query, &id, mode)?;
        let slot = if delivery == Delivery::Worker && mode == "deferred" {
            prepared::Slot::for_report(&id, query, &current, now)
        } else {
            None
        };
        if let Some(saved) = &slot
            && let Some(response) = saved.read(&tx, &id)?
        {
            tx.commit()?;
            drop(db);
            return deliver(path, &id, delivery, response, current, None, started);
        }
        let complete = current["coverage"]["complete"] == true;
        let snapshot = Snapshot {
            connection: &tx,
            file_id: &id.file,
            revision: id.revision,
            now: now.timestamp(),
            complete,
        };

        // The companion folds secondary data. Never reuse its presentation
        // for standalone reports, workers or clients that did not opt in.
        let compact = delivery == Delivery::Interactive
            && first(query, "dashboard_layout") == Some("compact");
        let cache_key = digest(&json!([
            id.selected,
            compact,
            current["last_capture_outcome"],
            current["image_backfill"],
            current["speed"]
        ]));
        let last = self.last.take().filter(|m| m.key == cache_key);
        let hit = last.is_some();
        let (response, material, attachment) = self.engine.visit(snapshot, |account| {
            let material = match last {
                Some(m) => m,
                None => Material::read(
                    &tx,
                    &selected,
                    account.prices(),
                    &current,
                    cache_key,
                    &id.selected,
                    compact,
                )?,
            };
            let speed = material.speed(query)?;
            let (panel, allowance_nav) = allowance::panel(
                account,
                &selected,
                &id.selected,
                page.as_ref(),
                mode,
                compact,
            )
            .context("render allowance")?;
            let (chart, breakdown_nav) = usage_chart::render(
                &tx,
                &selected,
                &material.data,
                account,
                usage_chart::Presentation { complete, compact },
                &id.chart,
                detail.as_ref(),
            )
            .context("render breakdown")?;
            let html = material::document(
                &selected.theme,
                &current,
                &material,
                &panel,
                &chart,
                &speed.html,
            );
            let mut payload =
                json!({"ledger_revision":id.revision,"cache_hit":hit,"report_scope":report_scope});
            payload["html"] = Value::String(html);
            payload["speed_navigation"] = speed.navigation;
            payload["breakdown_navigation"] = breakdown_nav;
            payload["allowance_navigation"] = allowance_nav;
            let entry = slot.as_ref().and_then(|slot| {
                let deadline = shared::deadline(account.report(), &selected).ok()?;
                slot.encode(&payload, deadline)
            });
            let attachment =
                if delivery == Delivery::Interactive && (mode != "deferred" || page.is_some()) {
                    usage_account::diagnostics::Projection::prepare(account)?
                        .map(Attachment::Diagnostics)
                } else {
                    entry.map(Attachment::Web)
                };
            Ok((payload, material, attachment))
        })?;
        tx.commit()?;
        drop(db);
        if material.reusable() {
            self.last = Some(material);
        }
        deliver(
            path,
            &id,
            delivery,
            response,
            current,
            attachment.as_ref(),
            started,
        )
    }
}

fn deliver(
    path: &Path,
    id: &Identity,
    delivery: Delivery,
    mut response: Value,
    current: Value,
    attachment: Option<&Attachment>,
    started: Instant,
) -> Result<Value> {
    if delivery != Delivery::ReadOnly {
        let writes = [
            Publication::prepare(Kind::BreakDown, &response["breakdown_navigation"], id)?,
            Publication::prepare(Kind::Allowance, &response["allowance_navigation"], id)?,
        ];
        receipts::publish_with_report(path, id, &writes, attachment)?;
    }
    response["status"] = current;
    response["elapsed_seconds"] = json!(started.elapsed().as_secs_f64());
    Ok(response)
}
