use super::*;
use crate::{Backend, Request, settings::Settings};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{
        Mutex,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
};

const LIMIT: Duration = Duration::from_secs(5);

struct Stub {
    events: Sender<String>,
    replies: Mutex<VecDeque<Value>>,
    audio: Mutex<Receiver<Result<bool>>>,
}

impl Backend for Stub {
    fn admit(&self, _: &Path, _: &Path) -> Result<()> {
        Ok(())
    }

    fn handle(&self, req: Request) -> Result<Value> {
        ensure!(req.path == "/v1/capture");
        let kind = &req.body["request_kind"];
        self.events.send(kind.as_str().unwrap().into())?;
        let mut reply = self.replies.lock().unwrap().pop_front().unwrap();
        reply["request_kind"] = kind.clone();
        Ok(reply)
    }

    fn resume_images(&self, _: &Path) -> Result<bool> {
        self.events.send("images".into())?;
        Ok(false)
    }

    fn resume_audio(&self, _: &Path, budget: u64, should_yield: &dyn Fn() -> bool) -> Result<bool> {
        ensure!((8 * MIB..=64 * MIB).contains(&budget) && !should_yield());
        self.events.send("audio".into())?;
        let audio = self.audio.lock().unwrap();
        let start = Instant::now();
        while !should_yield() {
            ensure!(start.elapsed() < LIMIT, "worker did not yield");
            match audio.recv_timeout(Duration::from_millis(5)) {
                Ok(outcome) => return outcome,
                Err(RecvTimeoutError::Timeout) => {}
                Err(error) => return Err(error.into()),
            }
        }
        self.events.send("yielded".into())?;
        Ok(true)
    }
}

fn pending() -> Value {
    json!({"outcome":"success","audio_backlog":true,"image_backlog":true})
}

fn public(reply: Reply, code: u16, kind: &str) {
    assert_eq!(reply.0, code);
    assert_eq!(reply.1["request_kind"], kind);
    for flag in ["audio_backlog", "image_backlog", "baseline_pending"] {
        assert!(reply.1.get(flag).is_none());
    }
}

struct Fixture {
    agent: Agent,
    startup: Arc<Flight>,
    events: Receiver<String>,
    audio: Sender<Result<bool>>,
    _root: tempfile::TempDir,
}

impl Fixture {
    fn new(replies: impl Into<VecDeque<Value>>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let dir = home.join(".codex-usage");
        std::fs::create_dir(&dir).unwrap();
        let lock = usage_ledger::CollectorLock::try_acquire(&dir)
            .unwrap()
            .unwrap();
        let path = home.join("settings.json");
        let settings = Settings::load(&path, Some(home)).unwrap();
        let (events, rx) = channel();
        let (tx, audio) = channel();
        let backend = Stub {
            events,
            replies: Mutex::new(replies.into()),
            audio: Mutex::new(audio),
        };
        let (agent, startup) = Agent::new(Arc::new(backend), settings, path, None, Arc::new(lock));
        Self {
            agent,
            startup,
            events: rx,
            audio: tx,
            _root: root,
        }
    }

    fn event(&self, expected: &str) {
        assert_eq!(self.events.recv_timeout(LIMIT).unwrap(), expected);
    }

    fn run(&self, test: impl FnOnce(&Agent)) {
        let agent = &self.agent;
        thread::scope(|scope| {
            let worker = scope.spawn(|| agent.worker(false));
            let result = catch_unwind(AssertUnwindSafe(|| test(agent)));
            agent.shutdown();
            worker.join().unwrap();
            if let Err(error) = result {
                std::panic::resume_unwind(error);
            }
        });
        assert!(self.events.try_recv().is_err());
    }
}

#[test]
fn mixed_passes_stop_on_block_or_error_without_an_extra_flight() {
    for outcome in [Ok(false), Err(anyhow::anyhow!("blocked"))] {
        let f = Fixture::new([pending(), json!({"outcome":"success"})]);
        f.run(|a| {
            f.event("startup");
            f.event("audio");
            let next = a.state().next;
            // Make the image timer expire while a Sound pass is inside the backend.
            a.state().idle.as_mut().unwrap().images = Some(Instant::now());
            f.audio.send(Ok(true)).unwrap();
            f.event("images");
            f.event("audio");
            f.audio.send(outcome).unwrap();
            let deadline = Instant::now() + LIMIT;
            while a.completions() < 4 {
                assert!(Instant::now() < deadline);
                thread::yield_now();
            }
            {
                let s = a.state();
                assert!(s.idle.as_ref().unwrap().next().is_none());
                assert!(s.active.is_none());
                assert_eq!(s.next, next);
            }
            public(a.manual(), 200, "manual");
            f.event("manual");
        });
    }
}

#[test]
#[cfg(unix)]
fn replacing_the_collector_lock_stops_idle_dispatch() {
    let f = Fixture::new([]);
    let a = &f.agent;
    let now = Instant::now();
    {
        let mut s = a.state();
        s.active = None;
        s.reset(now, true);
        s.idle = Some(Idle::default());
        assert!(s.can_resume(now));
    }
    let lock = a.home.join(".codex-usage/agent.lock");
    std::fs::rename(&lock, lock.with_extension("old")).unwrap();
    std::fs::File::create(&lock).unwrap();
    assert!(!a.resume(Pass::Images));
    assert!(!a.resume(Pass::Audio(16 * MIB)));
    assert!(f.events.try_recv().is_err());
}

#[test]
fn manual_interrupts_audio_and_returns_only_its_real_capture() {
    let f = Fixture::new([pending(), pending()]);
    f.run(|a| {
        f.event("startup");
        f.event("audio");
        let mut status = json!({});
        a.decorate(&mut status, a.completions());
        assert_eq!(status["capture_running"], false);
        public(a.manual(), 200, "manual");
        f.event("yielded");
        f.event("manual");
        f.event("audio");
        a.shutdown();
        f.event("yielded");
    });
}

#[test]
fn scheduled_tick_preempts_audio_and_baseline_precedes_both_queues() {
    let mut scheduled = pending();
    scheduled["baseline_pending"] = json!(true);
    let f = Fixture::new([pending(), scheduled, pending()]);
    f.run(|a| {
        f.event("startup");
        f.event("audio");
        a.state().next = Some(Instant::now());
        a.tick(None);
        f.event("yielded");
        f.event("scheduled");
        f.event("baseline");
        f.event("audio");
        a.shutdown();
        f.event("yielded");
    });
}

#[test]
fn disabling_revokes_an_inflight_pass_even_if_immediately_reenabled() {
    let f = Fixture::new([
        pending(),
        json!({"outcome":"failed","audio_backlog":true,
        "image_backlog":true,"baseline_pending":true}),
    ]);
    f.run(|a| {
        f.event("startup");
        f.event("audio");
        let enabled = a.settings();
        let mut disabled = enabled.clone();
        disabled.capture_interval_minutes = None;
        a.publish_settings(disabled);
        a.publish_settings(enabled);
        f.event("yielded");
        assert!(a.state().idle.is_none());
        public(a.manual(), 500, "manual");
        f.event("manual");
        let state = a.state();
        assert!(state.active.is_none());
        assert!(state.idle.as_ref().unwrap().next().is_none());
    });
}

#[test]
fn once_and_manual_only_never_arm_idle_work() {
    let once = Fixture::new([pending()]);
    once.agent.worker(true);
    public(once.startup.wait(), 200, "startup");
    assert!(once.agent.state().idle.is_none());
    once.event("startup");
    assert!(once.events.try_recv().is_err());

    let f = Fixture::new([pending(), pending()]);
    let mut disabled = f.agent.settings();
    disabled.capture_interval_minutes = None;
    f.agent.publish_settings(disabled);
    f.run(|a| {
        public(f.startup.wait(), 200, "startup");
        f.event("startup");
        assert!(a.state().idle.is_none());
        public(a.manual(), 200, "manual");
        f.event("manual");
        assert!(a.state().idle.is_none());
    });
}
