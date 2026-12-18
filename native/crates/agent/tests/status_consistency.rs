//! A read can pin the old completion time even when a writer retires
//! before the transport attaches runtime fields. Exercise the real listener.
mod common;

use anyhow::Result;
use common::{Fixture, Local, until};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::SeqCst},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::Duration,
};
use usage_agent::{Backend, Request};

type Gate = (Sender<()>, Receiver<()>);
const LIMIT: Duration = Duration::from_secs(3);

struct HeldRead {
    backend: Local,
    done: AtomicUsize,
    reads: Arc<AtomicUsize>,
    gates: Arc<Mutex<VecDeque<Gate>>>,
}

impl Backend for HeldRead {
    fn admit(&self, home: &Path, path: &Path) -> Result<()> {
        self.backend.admit(home, path)
    }

    fn stop(&self) {
        self.backend.stop()
    }

    fn handle(&self, req: Request) -> Result<Value> {
        if req.path == "/v1/capture" {
            let result = self.backend.handle(req)?;
            self.done.fetch_add(1, SeqCst);
            return Ok(result);
        }
        self.reads.fetch_add(1, SeqCst);
        let value = json!({"checkpoint":self.done.load(SeqCst)});
        let gate = self.gates.lock().unwrap().pop_front();
        if let Some((pinned, resume)) = gate {
            pinned.send(())?;
            resume.recv_timeout(LIMIT)?;
        }
        if req.path.starts_with("/v1/companion/") {
            Ok(json!({"data":value}))
        } else {
            Ok(value)
        }
    }
}

fn run(path: &str, startup: bool, fail: bool, overlaps: usize) {
    let f = Fixture::new();
    *f.backend.blocked.lock().unwrap() = startup;
    let reads = Arc::<AtomicUsize>::default();
    let gates = Arc::new(Mutex::new(VecDeque::new()));
    let server = f.launch_with(
        &[],
        HeldRead {
            backend: Local(f.backend.clone()),
            done: AtomicUsize::new(0),
            reads: reads.clone(),
            gates: gates.clone(),
        },
    );
    let mut writer = server.connect();
    if startup {
        until(|| !f.backend.captures().is_empty());
    } else {
        until(|| writer.get("/v1/status").1["capture_running"] == false);
    }
    f.backend.fail.store(fail, SeqCst);
    let mut reader = server.connect();
    let post = path == "/v1/companion/query";
    let expected = if post { 1 } else { 2 };
    let mut checkpoints = Vec::new();
    for _ in 0..overlaps {
        let (pinned, observe) = channel();
        let (go, resume) = channel();
        gates.lock().unwrap().push_back((pinned, resume));
        checkpoints.push((observe, go));
    }
    let before = reads.load(SeqCst);
    let (code, result) = thread::scope(|scope| {
        let request = scope.spawn(move || {
            if post {
                reader.post(path, json!({"kind":"health"}))
            } else {
                reader.get(path)
            }
        });
        for (observe, go) in checkpoints {
            observe.recv_timeout(LIMIT).unwrap();
            if startup {
                f.backend.release();
                until(|| writer.get("/v1/status").1["capture_running"] == false);
            } else {
                let (code, _) = writer.post("/v1/capture", json!({}));
                assert_eq!(code, if fail { 500 } else { 200 });
            }
            go.send(()).unwrap();
        }
        request.join().unwrap()
    });
    assert_eq!(code, 200);
    let status = match path {
        "/v1/status" => &result,
        "/v1/health" => &result["status"],
        _ => &result["data"],
    };
    if !startup {
        assert_eq!(reads.load(SeqCst) - before, expected);
    }
    // If both reads overlap, or a POST must not be retried, the old
    // snapshot must not be presented to clients as an idle checkpoint.
    if post || overlaps > 1 {
        assert_eq!(status["capture_running"], true);
    } else {
        assert_eq!(status["capture_running"], false);
        assert_eq!(status["checkpoint"], if startup { 1 } else { 2 });
    }
    let (_, latest) = writer.get("/v1/status");
    assert_eq!(latest["capture_running"], false);
    assert_eq!(latest["checkpoint"], f.backend.captures().len());
    server.stop();
}

#[test]
fn startup_cannot_present_the_previous_completion_as_idle() {
    run("/v1/status", true, false, 1);
}

#[test]
fn manual_capture_ending_during_health_is_visible_even_after_failure() {
    run("/v1/health", false, true, 1);
    run("/v1/companion/health", false, false, 1);
}

#[test]
fn overlapping_reads_are_bounded_and_never_replay_a_post() {
    run("/v1/status", false, false, 2);
    run("/v1/companion/query", false, false, 1);
}
