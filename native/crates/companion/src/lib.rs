//! Private schema-1 observations. The host owns capture and scheduling.
mod allowance;
mod contract;
mod language;
mod ledger;
mod projection;
mod snapshots;
mod storage;
mod storage_projection;

use anyhow::Result;
use chrono::Utc;
pub use contract::CompanionError;
use contract::{Handles, error, fields, string};
use serde_json::Value;
use snapshots::Store;
use std::{path::Path, sync::Mutex};
use usage_storage::Jobs;

#[derive(Default)]
pub struct Companion {
    storage: storage::Storage,
    handles: Handles,
    usage: Mutex<Store>,
}

impl Companion {
    pub fn query(
        &self,
        home: &Path,
        settings: &Value,
        body: &Value,
        storage: &Jobs,
    ) -> Result<Value> {
        self.dispatch(home, settings, body, storage).map_err(|e| {
            if e.is::<CompanionError>() {
                e
            } else {
                anyhow::anyhow!("query_failed")
            }
        })
    }

    fn dispatch(
        &self,
        home: &Path,
        settings: &Value,
        body: &Value,
        storage: &Jobs,
    ) -> Result<Value> {
        let kind = string(body, "kind")?;
        match kind {
            "storage_job" | "storage_cancel" => {
                self.storage.control(home, &self.handles, body, storage)
            }
            "storage_start" => self.storage.start(home, &self.handles, body, storage),
            "storage" => self.storage.inventory(home, &self.handles, body, storage),
            "health" => {
                fields(body, &["kind"])?;
                ledger::health(home)
            }
            "capture" => {
                fields(body, &["kind"])?;
                Err(error("action_unavailable"))
            }
            _ => {
                let mut store = self.usage.lock().map_err(|_| error("query_failed"))?;
                ledger::query(
                    home,
                    settings,
                    body,
                    kind,
                    &self.handles,
                    &mut store,
                    Utc::now(),
                )
            }
        }
    }
}
