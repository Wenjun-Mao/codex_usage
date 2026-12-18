use crate::{ApiError, Request, error::Reply, schedule::Agent, service};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub struct Incoming {
    pub method: String,
    pub path: String,
    pub query: BTreeMap<String, Vec<String>>,
    pub body: Value,
}

impl Agent {
    pub fn dispatch(&self, req: Incoming) -> Reply {
        if self.stopped() {
            return Reply::error(503, "collector stopping");
        }
        let companion = req.path.starts_with("/v1/companion/");
        self.route(req)
            .unwrap_or_else(|err| Reply::backend_error(&err, companion))
    }

    fn route(&self, mut req: Incoming) -> Result<Reply> {
        let mut status = 200;
        let health = req.path == "/v1/health";
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/v1/settings") => return Ok(Reply(200, json!(self.settings()))),
            ("POST", "/v1/settings") => {
                let _guard = self.settings_writer.lock().unwrap();
                let current = self.settings();
                let settings = current.update(req.body)?;
                let managed = self.backend.managed_rollout();
                let _selection = if managed {
                    self.backend.admit_settings(&self.path)?;
                    Some(crate::private::lock_settings(&self.path)?)
                } else {
                    None
                };
                if !crate::selection::matches_current(&self.path, &current, managed)? {
                    return Err(ApiError::conflict(
                        "settings_changed",
                        "Collector settings changed. Restart before editing them.",
                    )
                    .into());
                }
                settings.save(self.backend.as_ref(), &self.path)?;
                let payload = json!(settings);
                self.publish_settings(settings);
                return Ok(Reply(200, payload));
            }
            ("GET", "/v1/service") => {
                return Ok(Reply(200, service::control(self.backend.as_ref(), false)?));
            }
            ("POST", "/v1/shutdown") => return Ok(Reply(202, json!({"stopping":true}))),
            ("POST", "/v1/capture") => return Ok(self.manual()),
            ("GET", "/v1/health") => {
                req.path = "/v1/status".into();
                req.query.clear();
            }
            (
                "GET",
                "/v1/status"
                | "/v1/report"
                | "/v1/agent-activity"
                | "/v1/allowance/diagnostics"
                | "/v1/projects"
                | "/v1/tasks"
                | "/v1/transitions"
                | "/v1/storage/snapshot"
                | "/v1/migration/plan"
                | "/v1/companion/health",
            ) => {}
            ("POST", "/v1/companion/query") if req.body["kind"] == "capture" => {
                if req.body.as_object().is_none_or(|v| v.len() != 1) {
                    return Err(ApiError::companion("invalid_request").into());
                }
                return companion_capture(self.manual());
            }
            ("POST", "/v1/companion/query") => {}
            ("POST", "/v1/storage/jobs") => {
                if !req.body["tree_id"]
                    .as_str()
                    .is_some_and(|id| !id.trim().is_empty())
                {
                    return Err(ApiError::bad_request("tree_id is required").into());
                }
                status = 202;
            }
            ("POST", "/v1/migration/run") => {
                if let Some(value) = req.body.get("precedence")
                    && !value
                        .as_object()
                        .is_some_and(|m| m.values().all(Value::is_string))
                {
                    return Err(ApiError::bad_request("precedence must be a string map").into());
                }
            }
            ("GET", path) if path.starts_with("/v1/jobs/") => job(path)?,
            ("POST", path) if path.starts_with("/v1/jobs/") && path.ends_with("/cancel") => {
                job(path.strip_suffix("/cancel").unwrap())?
            }
            _ => return Err(ApiError::not_found("not found").into()),
        }
        let decorate = req.path == "/v1/status";
        let private_health = req.path == "/v1/companion/health"
            || (req.path == "/v1/companion/query" && req.body["kind"] == "health");
        let request = Request {
            method: req.method,
            path: req.path,
            query: req.query,
            body: req.body,
            home: self.home.clone(),
            settings: json!(self.settings()),
        };
        let (mut payload, mut runtime) = if decorate || private_health {
            self.health_snapshot(request)?
        } else {
            (self.backend.handle(request)?, Value::Null)
        };
        ensure!(
            payload.is_object(),
            "collector backend must return an object"
        );
        if private_health && payload["data"].is_object() {
            for field in ["next_capture_seconds", "capture_running"] {
                payload["data"][field] = runtime[field].take();
            }
        }
        if decorate {
            if let (Some(fields), Value::Object(extra)) = (payload.as_object_mut(), runtime) {
                fields.extend(extra);
            }
            if health {
                let capabilities = payload
                    .get("capabilities")
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                payload =
                    json!({"ok":true,"api_version":1,"capabilities":capabilities,"status":payload});
            }
        }
        Ok(Reply(status, payload))
    }

    fn health_snapshot(&self, request: Request) -> Result<(Value, Value)> {
        // Only these read-only GETs can be retried. Never hold the scheduler
        // lock over a backend read, and never replay a companion POST.
        let retry = (request.method == "GET").then(|| request.clone());
        let read = |req| -> Result<_> {
            let before = self.completions();
            let payload = self.backend.handle(req)?;
            let mut runtime = json!({});
            let changed = self.decorate(&mut runtime, before);
            Ok(((payload, runtime), changed))
        };
        let (result, changed) = read(request)?;
        if changed && let Some(again) = retry {
            return Ok(read(again)?.0);
        }
        Ok(result)
    }
}

// Project the original capture result before returning it to the private
// companion. A second status request could observe a different generation.
fn companion_capture(Reply(_, value): Reply) -> Result<Reply> {
    ensure!(value["run_id"].is_i64(), "capture did not return a run");
    let s = &value["status"];
    let mut coverage = s["coverage"].clone();
    if let Some(obj) = coverage.as_object_mut() {
        obj.remove("source_state");
    }
    Ok(Reply(
        200,
        json!({"schema_version":1,"data":{
            "run_id":value["run_id"],"request_kind":value["request_kind"],"outcome":value["outcome"],
            "elapsed_seconds":value["elapsed_seconds"],"error_code":if value["outcome"]=="success"{None}else{Some("capture_failed")},
            "status":{"ledger_revision":s["ledger_revision"],"last_capture_at":s["last_capture_at"],
                "last_capture_outcome":s["last_capture_outcome"],"coverage":coverage,"image_backfill":s["image_backfill"]}
        }}),
    ))
}

fn job(path: &str) -> Result<()> {
    let id = path.strip_prefix("/v1/jobs/").unwrap_or_default();
    if id.is_empty() || id.len() > 100 || id.contains('/') {
        return Err(ApiError::bad_request("invalid operation id").into());
    }
    Ok(())
}
