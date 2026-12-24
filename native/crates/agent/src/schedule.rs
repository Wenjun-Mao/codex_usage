use crate::{Backend, Request, error::Reply, settings::Settings, watcher::Dirty};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

pub(crate) struct Agent {
    pub maintenance: crate::maintenance::Maintenance,
    pub backend: Arc<dyn Backend>,
    pub home: PathBuf,
    pub path: PathBuf,
    pub stopping: Arc<AtomicBool>,
    pub dirty: Dirty,
    audit: Option<PathBuf>,
    state: Mutex<State>,
    work: Condvar,
    pub settings_writer: Mutex<()>,
}

struct State {
    settings: Settings,
    next: Option<Instant>,
    active: Option<Arc<Flight>>,
    completed: u64,
    manual: bool,
    last_wall: SystemTime,
}

pub(crate) struct Flight {
    kind: &'static str,
    result: Mutex<Option<Reply>>,
    done: Condvar,
}

impl Flight {
    pub fn finished(&self) -> bool {
        self.result.lock().unwrap().is_some()
    }
    fn new(kind: &'static str) -> Arc<Self> {
        Arc::new(Self {
            kind,
            result: Mutex::new(None),
            done: Condvar::new(),
        })
    }

    pub fn wait(&self) -> Reply {
        let result = self.result.lock().unwrap();
        self.done
            .wait_while(result, |v| v.is_none())
            .unwrap()
            .as_ref()
            .unwrap()
            .clone()
    }

    fn complete(&self, reply: Reply) {
        *self.result.lock().unwrap() = Some(reply);
        self.done.notify_all();
    }
}

impl State {
    fn reset(&mut self, now: Instant, success: bool) {
        self.next = self
            .settings
            .capture_interval_minutes
            .map(|n| now + Duration::from_secs(if success { n as u64 * 60 } else { 60 }));
    }

    fn due(&mut self, now: Instant, wall: SystemTime) -> Option<&'static str> {
        let elapsed = wall.duration_since(self.last_wall).unwrap_or_default();
        self.last_wall = wall;
        if elapsed > Duration::from_secs(60) {
            Some("wake-catch-up")
        } else if self.next.is_some_and(|due| due <= now) {
            Some("scheduled")
        } else {
            None
        }
    }
}

impl Agent {
    pub fn new(
        backend: Arc<dyn Backend>,
        settings: Settings,
        path: PathBuf,
        audit: Option<PathBuf>,
        owner: Arc<usage_ledger::CollectorLock>,
    ) -> (Self, Arc<Flight>) {
        let startup = Flight::new("startup");
        let state = State {
            next: settings.capture_interval_minutes.map(|_| Instant::now()),
            settings,
            active: Some(startup.clone()),
            completed: 0,
            manual: false,
            last_wall: SystemTime::now(),
        };
        let agent = Self {
            maintenance: crate::maintenance::Maintenance::new(owner),
            backend,
            home: state.settings.codex_home.clone(),
            path,
            audit,
            state: Mutex::new(state),
            work: Condvar::new(),
            dirty: Dirty::default(),
            stopping: Arc::new(AtomicBool::new(false)),
            settings_writer: Mutex::new(()),
        };
        (agent, startup)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn settings(&self) -> Settings {
        self.state().settings.clone()
    }

    pub fn publish_settings(&self, settings: Settings) {
        let mut s = self.state();
        s.settings = settings;
        s.reset(Instant::now(), true);
        self.work.notify_one();
    }

    pub fn completions(&self) -> u64 {
        self.state().completed
    }

    // A read can pin the previous completion while the new capture is
    // committing. Never label that snapshot idle after the worker retires.
    pub fn decorate(&self, value: &mut Value, before: u64) -> bool {
        let s = self.state();
        let changed = before != s.completed;
        value["agent_pid"] = json!(std::process::id());
        value["api_version"] = json!(1);
        value["codex_home"] = json!(self.home);
        value["capture_running"] = json!(changed || s.active.is_some());
        value["next_capture_seconds"] = json!(
            s.next
                .map(|d| d.saturating_duration_since(Instant::now()).as_secs_f64())
        );
        value["dirty_paths"] = json!(self.dirty.len());
        drop(s);
        value["storage_maintenance"] = self.maintenance.status();
        changed
    }

    pub fn stopped(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }
    pub fn shutdown(&self) {
        let _guard = self.state();
        self.stopping.store(true, Ordering::Release);
        self.work.notify_all();
    }

    pub fn tick(&self, watch_event: Option<&'static str>) {
        let mut s = self.state();
        let due = s.due(Instant::now(), SystemTime::now());
        if s.active.is_none()
            && !self.stopped()
            && let Some(kind) = watch_event.or(due)
        {
            s.active = Some(Flight::new(kind));
            self.work.notify_one();
        }
        if s.active.is_none() && !self.stopped() {
            self.maintenance.tick();
        }
    }

    pub fn manual(&self) -> Reply {
        let flight = {
            let mut s = self.state();
            if self.stopped() {
                return Reply::error(503, "collector stopping");
            }
            s.manual = true;
            let flight = s
                .active
                .get_or_insert_with(|| Flight::new("manual"))
                .clone();
            self.work.notify_one();
            flight
        };
        flight.wait()
    }

    pub fn worker(&self, once: bool) {
        let mut backlog = false;
        loop {
            if backlog && !once {
                backlog = self.idle_image_pass();
                if backlog {
                    continue;
                }
            }
            let flight = {
                let mut s = self
                    .work
                    .wait_while(self.state(), |s| s.active.is_none() && !self.stopped())
                    .unwrap();
                if self.stopped() {
                    if let Some(job) = s.active.take() {
                        job.complete(Reply::error(503, "collector stopping"))
                    }
                    return;
                }
                s.active.as_ref().unwrap().clone()
            };
            let mut reply = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.capture(flight.kind)
            }))
            .unwrap_or_else(|_| Reply::internal());
            let pending = reply
                .1
                .as_object_mut()
                .and_then(|m| m.remove("image_backlog"));
            backlog = reply.0 == 200 && pending == Some(Value::Bool(true));
            // Ingestion commits staged replacements before later recovery
            // steps, including when a later step returns a failed capture.
            if reply.1["stats"]["rebuilt_files"].as_u64().unwrap_or(0) > 0 {
                self.maintenance.rebuilt();
            }
            // Only an explicit backend continuation is authoritative. Partial
            // coverage can include stale/missing files that will never advance.
            let more = reply.0 == 200
                && reply
                    .1
                    .as_object_mut()
                    .and_then(|m| m.remove("baseline_pending"))
                    == Some(Value::Bool(true));
            let mut s = self.state();
            if flight.kind != "baseline" || s.manual || reply.0 != 200 {
                s.reset(Instant::now(), reply.0 == 200);
            }
            // Until the one-shot listener closes, a racing POST must still
            // join this result. There won't be a worker for a second flight.
            if !once {
                s.active = (more && !self.stopped()).then(|| Flight::new("baseline"));
            }
            s.manual = false;
            s.completed = s.completed.wrapping_add(1);
            flight.complete(reply);
            if once {
                return;
            }
        }
    }

    // Keep the single capture worker available between bounded image passes.
    // An incoming manual request gets its own capture, never a maintenance reply.
    fn idle_image_pass(&self) -> bool {
        let (state, timeout) = self
            .work
            .wait_timeout_while(self.state(), Duration::from_secs(3), |s| {
                s.active.is_none()
                    && s.settings.capture_interval_minutes.is_some()
                    && !self.stopped()
            })
            .unwrap();
        if !timeout.timed_out()
            || state.active.is_some()
            || self.stopped()
            || state.settings.capture_interval_minutes.is_none()
        {
            return false;
        }
        drop(state);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.backend.resume_images(&self.home)
        }));
        let mut state = self.state();
        state.completed = state.completed.wrapping_add(1);
        matches!(result, Ok(Ok(true)))
    }

    fn capture(&self, kind: &str) -> Reply {
        let mut body = json!({"request_kind":kind,"preferred_paths":self.dirty.drain()});
        if let Some(audit) = &self.audit {
            body["audit_path"] = json!(audit);
        }
        let req = Request {
            method: "POST".into(),
            path: "/v1/capture".into(),
            query: Default::default(),
            body,
            home: self.home.clone(),
            settings: json!(self.settings()),
        };
        match self.backend.handle(req) {
            Ok(value) if value["outcome"] == "success" => Reply(200, value),
            Ok(value) if value["outcome"].is_string() => Reply(500, value),
            Ok(_) => Reply::internal(),
            Err(error) => Reply::backend_error(&error, false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn elapsed_schedule_uses_monotonic_time_and_detects_wall_clock_suspend() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::load(&dir.path().join("settings.json"), Some(dir.path())).unwrap();
        let mut wall = SystemTime::now();
        let now = Instant::now();
        let mut s = State {
            settings,
            next: None,
            active: None,
            completed: 0,
            manual: false,
            last_wall: wall,
        };
        s.reset(now, true);
        assert_eq!(s.next, Some(now + Duration::from_secs(900)));
        wall -= Duration::from_secs(100);
        assert_eq!(s.due(now + Duration::from_secs(899), wall), None);
        assert_eq!(
            s.due(now + Duration::from_secs(900), wall),
            Some("scheduled")
        );
        s.settings.capture_interval_minutes = None;
        s.reset(now, false);
        assert_eq!(s.next, None);
        assert_eq!(
            s.due(now, wall + Duration::from_secs(61)),
            Some("wake-catch-up")
        );
    }
}
