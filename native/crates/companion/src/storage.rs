use crate::{
    contract::{Handles, error, fields, ids, limit, scalar_fields, string},
    snapshots::{Observation, Rows, Store},
    storage_projection::{envelope, tree},
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use usage_storage::{Jobs, QueueFull, SelectedJob};

#[derive(Default)]
pub struct Storage {
    pages: Mutex<Store>,
    jobs: Mutex<HashMap<String, Binding>>,
}

struct Binding {
    home: PathBuf,
    snapshot: String,
    tree_id: String,
    expires: Instant,
    job: SelectedJob,
}

impl Binding {
    fn retained(&self, now: Instant) -> bool {
        self.job.live() && (now < self.expires || !self.job.finished())
    }

    fn project(&self, handles: &Handles, status: &Value) -> Result<Value> {
        let code = if status["state"] != "failed" {
            None
        } else if status["error"]
            .as_str()
            .is_some_and(|s| s.starts_with("StorageSelectionChanged:"))
        {
            Some("selection_changed")
        } else {
            Some("analysis_failed")
        };
        let result = if status["state"] == "completed" {
            let raw = &status["result"];
            let counts = scalar_fields(
                &raw["analysis"],
                "files_total files_analyzed files_unchanged
                files_appended full_scans append_fallbacks source_bytes_read",
            );
            let findings = tree(&self.home, handles, &raw["task_tree"], &self.tree_id)?;
            json!({"counts":counts,"tree":findings})
        } else {
            Value::Null
        };
        let progress = scalar_fields(
            &status["progress"],
            "completed_files total_files completed_bytes total_bytes",
        );
        Ok(json!({"schema_version":1,"data":{
            "job_id":status["operation_id"],"state":status["state"],"error_code":code,
            "created_at":status["created_at"],"completed_at":status["completed_at"],
            "snapshot_id":self.snapshot,"tree_id":self.tree_id,"progress":progress,"result":result
        }}))
    }
}

impl Storage {
    pub fn start(
        &self,
        home: &Path,
        handles: &Handles,
        body: &Value,
        jobs: &Jobs,
    ) -> Result<Value> {
        fields(body, &["kind", "snapshot_id", "tree_id"])?;
        let token = string(body, "snapshot_id")?;
        let id = string(body, "tree_id")?;
        let selection = self
            .pages
            .lock()
            .map_err(|_| error("query_failed"))?
            .selection(home, token, id)?;
        let mut owned = self.jobs.lock().map_err(|_| error("query_failed"))?;
        let now = Instant::now();
        owned.retain(|_, job| job.retained(now));
        if owned.len() >= 32 {
            return Err(error("too_many_jobs"));
        }
        let (job, queued) = jobs.start_selected(home, selection).map_err(|e| {
            if e.is::<QueueFull>() {
                error("too_many_jobs")
            } else {
                e
            }
        })?;
        let binding = Binding {
            home: home.into(),
            snapshot: token.into(),
            tree_id: id.into(),
            expires: now + Duration::from_secs(3600),
            job,
        };
        let result = binding.project(handles, &queued)?;
        owned.insert(string(&queued, "operation_id")?.into(), binding);
        Ok(result)
    }

    pub fn control(
        &self,
        home: &Path,
        handles: &Handles,
        body: &Value,
        jobs: &Jobs,
    ) -> Result<Value> {
        fields(body, &["kind", "job_id"])?;
        let unknown = || error("job_unknown");
        let id = body["job_id"].as_str().ok_or_else(unknown)?;
        let owned = self.jobs.lock().map_err(|_| error("query_failed"))?;
        let binding = owned
            .get(id)
            .filter(|b| b.home == home && b.retained(Instant::now()))
            .ok_or_else(unknown)?;
        let cancel = body["kind"] == "storage_cancel";
        let status = if cancel {
            binding.job.cancel(jobs)
        } else {
            binding.job.status(jobs)
        }
        .map_err(|_| unknown())?;
        let mut result = binding.project(handles, &status)?;
        result["cancellation_requested"] = cancel.into();
        Ok(result)
    }

    pub fn inventory(
        &self,
        home: &Path,
        handles: &Handles,
        body: &Value,
        jobs: &Jobs,
    ) -> Result<Value> {
        if body.get("cursor").is_some() {
            fields(body, &["kind", "cursor"])?;
            let cursor = string(body, "cursor")?;
            return self
                .pages
                .lock()
                .map_err(|_| error("query_failed"))?
                .next(home, "storage", cursor);
        }
        fields(body, &["kind", "project_ids", "limit"])?;
        let size = limit(body)?;
        let ids = ids(body)?;
        let keys = handles.projects(home, &ids)?;
        // Inventory may wait for the diagnostics database. Do not hold a
        // snapshot, selection, or job lock across that wait.
        let (mut snapshot, mut selections) = jobs.selectable_snapshot(home, &keys)?;
        let envelope = envelope(&snapshot, &ids)?;
        let trees = snapshot["task_trees"]
            .as_array_mut()
            .context("missing trees")?;
        trees.sort_unstable_by(|a, b| {
            Reverse(a["total_bytes"].as_u64())
                .cmp(&Reverse(b["total_bytes"].as_u64()))
                .then_with(|| a["root_task_id"].as_str().cmp(&b["root_task_id"].as_str()))
        });
        let mut rows = Rows::storage(&keys);
        for raw in trees {
            let root = raw["root_task_id"].as_str().context("missing tree ID")?;
            let id = handles.issue(home, "tree", root)?;
            let selection = selections.remove(root).context("missing selection")?;
            rows.add_tree(tree(home, handles, raw, &id)?, root, selection)?;
        }
        let mut store = self.pages.lock().map_err(|_| error("query_failed"))?;
        store.first(
            home,
            Observation::page(envelope, rows),
            "storage",
            "tree",
            size,
        )
    }
}
