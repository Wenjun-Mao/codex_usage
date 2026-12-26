use crate::{capture, metadata, profile::Profile};
use anyhow::{Context, Result};
use chrono::Utc;
use serde_json::{Value, json};
use std::{path::Path, sync::Mutex};
use usage_agent::{ApiError, Backend, Request};
use usage_companion::{Companion, CompanionError};
use usage_dashboard::Dashboard;
use usage_query::{Selection, first};
use usage_storage::{Jobs, QueueFull};

#[derive(Default)]
pub struct Collector {
    profile: Profile,
    reports: Mutex<Dashboard>,
    companion: Companion,
    storage: Jobs,
    writer: Mutex<capture::Writer>,
}

impl Collector {
    fn idle(&self, pass: impl FnOnce(&mut capture::Writer) -> Result<bool>) -> Result<bool> {
        let Ok(mut writer) = self.writer.try_lock() else {
            return Ok(false);
        };
        // Catch inside the guard: a failed optional pass consumes its own
        // grant, but must not poison the writer for all future captures.
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pass(&mut writer)))
            .unwrap_or(Ok(false))
    }

    fn companion(&self, r: &Request) -> Result<Value> {
        let health = json!({"kind":"health"});
        let payload = if r.path == "/v1/companion/health" {
            &health
        } else {
            &r.body
        };
        self.companion
            .query(&r.home, &r.settings, payload, &self.storage)
            .map_err(|e| match e.downcast_ref::<CompanionError>() {
                Some(e) => ApiError::companion(&e.code).into(),
                None => e,
            })
    }

    fn storage(&self, r: &Request) -> Result<Value> {
        match r.path.as_str() {
            "/v1/storage/snapshot" => {
                let keys = r
                    .query
                    .get("project_key")
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                usage_storage::snapshot(&r.home, keys)
            }
            "/v1/storage/jobs" => {
                let tree = r.body["tree_id"]
                    .as_str()
                    .ok_or_else(|| ApiError::bad_request("tree_id required"))?;
                self.storage.start(&r.home, tree).map_err(|e| {
                    if e.is::<QueueFull>() {
                        ApiError::unavailable("storage queue is full").into()
                    } else {
                        ApiError::bad_request("unknown storage tree").into()
                    }
                })
            }
            p => {
                let id = p.strip_prefix("/v1/jobs/").context("invalid job path")?;
                let result = if let Some(id) = id.strip_suffix("/cancel") {
                    self.storage.cancel(id)
                } else {
                    self.storage.status(id)
                };
                result.map_err(|_| ApiError::bad_request("operation not found").into())
            }
        }
    }
}

impl Backend for Collector {
    fn resume_images(&self, home: &Path) -> Result<bool> {
        self.idle(|writer| writer.resume_images(home, &self.profile))
    }

    fn resume_audio(
        &self,
        home: &Path,
        budget: u64,
        should_yield: &dyn Fn() -> bool,
    ) -> Result<bool> {
        // A publication between a report's read and receipt registration
        // would expire its scope. Retry after the active render finishes.
        let _report = match self.reports.try_lock() {
            Ok(lock) => lock,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(true),
            Err(std::sync::TryLockError::Poisoned(_)) => return Ok(false),
        };
        self.idle(|writer| writer.resume_audio(home, &self.profile, budget, should_yield))
    }

    fn managed_rollout(&self) -> bool {
        self.profile.managed()
    }

    fn allow_host_services(&self) -> bool {
        self.managed_rollout()
    }

    fn admit_settings(&self, path: &Path) -> Result<()> {
        self.profile.settings(path)
    }

    fn admit(&self, home: &Path, settings: &Path) -> Result<()> {
        self.profile.admit(home, settings)
    }

    fn handle(&self, r: Request) -> Result<Value> {
        self.profile.check_home(&r.home)?;
        let path = r.home.join(".codex-usage/usage-ledger.sqlite3");
        let now = Utc::now();
        match r.path.as_str() {
            "/v1/capture" => {
                let mut writer = self
                    .writer
                    .lock()
                    .map_err(|_| ApiError::unavailable("writer interrupted"))?;
                capture::run(&path, &r, &self.profile, &mut writer)
            }
            "/v1/report" => {
                let mut dashboard = self
                    .reports
                    .lock()
                    .map_err(|_| ApiError::unavailable("report interrupted"))?;
                dashboard.report(&path, &r.settings, &r.query, Utc::now())
            }
            "/v1/companion/query" | "/v1/companion/health" => self.companion(&r),
            name if name.starts_with("/v1/storage/") || name.starts_with("/v1/jobs/") => {
                self.storage(&r)
            }
            "/v1/migration/plan" => {
                usage_legacy::plan(&self.profile.import_root(&r.home)?, &r.home)
            }
            "/v1/migration/run" => {
                let _permit = self
                    .writer
                    .lock()
                    .map_err(|_| ApiError::unavailable("writer interrupted"))?;
                let empty = json!({});
                let choices = r.body.get("precedence").unwrap_or(&empty);
                usage_legacy::migrate(&self.profile.import_root(&r.home)?, &r.home, choices)
                    .map_err(|e| {
                        if let Some(reason) = e.downcast_ref::<usage_legacy::InvalidPrecedence>() {
                            ApiError::bad_request(reason.to_string()).into()
                        } else {
                            e
                        }
                    })
            }
            name => {
                let db = usage_ledger::open_reader(&path)?;
                let tx = db.unchecked_transaction()?;
                match name {
                    "/v1/status" => metadata::status(&tx, &r.settings, now),
                    "/v1/projects" => Ok(
                        json!({"projects":usage_dashboard::projects(&tx,r.settings["auto_project_transitions"]!=false)?}),
                    ),
                    "/v1/tasks" => metadata::tasks(&tx, first(&r.query, "project_key")),
                    "/v1/transitions" => metadata::transitions(&tx),
                    "/v1/allowance/diagnostics" => usage_probe::diagnostics(&tx),
                    "/v1/agent-activity" => {
                        let mut query = r.query;
                        query.remove("theme");
                        let selection = Selection::parse(&query, &r.settings, now)
                            .map_err(|_| ApiError::bad_request("invalid export selection"))?;
                        usage_query::export(&tx, &selection)
                    }
                    _ => Err(ApiError::not_found("not found").into()),
                }
            }
        }
    }
    fn stop(&self) {
        self.storage.stop();
    }
}

#[cfg(test)]
#[test]
fn idle_work_skips_a_busy_writer_and_cannot_poison_it() -> Result<()> {
    let collector = Collector::default();
    let report = collector.reports.lock().unwrap();
    assert!(collector.resume_audio(Path::new("unused"), 8 << 20, &|| false)?);
    drop(report);
    assert!(!collector.resume_audio(Path::new("unused"), 8 << 20, &|| false)?);
    let writer = collector.writer.lock().unwrap();
    assert!(!collector.idle(|_| Ok(true))?);
    drop(writer);
    assert!(!collector.idle(|_| panic!("interrupted idle pass"))?);
    assert!(collector.writer.try_lock().is_ok());
    Ok(())
}
