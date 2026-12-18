use crate::credits::Credits;
use crate::discovery::candidates;
use crate::model::{self, Observation};
use crate::process::Server;
use chrono::Utc;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{ChildStdin, ChildStdout};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

const METHODS: [&str; 3] = [
    "account/read",
    "account/rateLimits/read",
    "account/usage/read",
];
const MAX_FRAME: u64 = 262144;
type Reply = Result<Value, &'static str>;

pub(crate) struct Readout {
    pub timestamp: String,
    pub plan: String,
    pub lifetime: Option<i64>,
    pub points: Vec<Observation>,
    pub credits: Credits,
    pub diagnostics: String,
}

struct Rpc {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    deadline: Instant,
}

impl Rpc {
    fn send(&mut self, value: Value) -> Result<(), &'static str> {
        writeln!(self.input, "{value}").map_err(|_| "write_failed")
    }

    fn call(&mut self, id: usize, method: &str, params: Value) -> Reply {
        self.send(json!({"id":id,"method":method,"params":params}))?;
        let mut line = Vec::new();
        loop {
            if Instant::now() >= self.deadline {
                return Err("timeout");
            }
            line.clear();
            let n = self
                .output
                .by_ref()
                .take(MAX_FRAME + 1)
                .read_until(b'\n', &mut line)
                .map_err(|_| "read_failed")?;
            if n == 0 {
                return Err("process_exited");
            }
            if n as u64 > MAX_FRAME {
                return Err("oversized_frame");
            }
            let mut msg: Value = serde_json::from_slice(&line).map_err(|_| "malformed_frame")?;
            if !msg.is_object() {
                return Err("malformed_frame");
            }
            if msg.get("method").is_some() {
                if let Some(server_id) = msg.get("id") {
                    self.send(json!({"id":server_id,"error":{"code":-32601,"message":"Unsupported client request"}}))?;
                }
                continue;
            }
            if msg["id"] != id {
                continue;
            }
            if msg.get("error").is_some() {
                return Err("method_failed");
            }
            if !msg["result"].is_object() {
                return Err("malformed_result");
            }
            return Ok(msg["result"].take());
        }
    }

    fn run(mut self, replies: mpsc::Sender<Reply>) {
        if self
            .call(
                1,
                "initialize",
                json!({"clientInfo":{"name":"codex-usage","version":crate::VERSION},
                                            "capabilities":{}}),
            )
            .is_err()
            || self
                .send(json!({"method":"initialized","params":{}}))
                .is_err()
            || replies.send(Ok(Value::Null)).is_err()
        {
            return;
        }
        for (i, method) in METHODS.iter().enumerate() {
            let params = if i == 0 {
                json!({"refreshToken":false})
            } else {
                json!({})
            };
            let reply = self.call(i + 2, method, params);
            let fatal =
                matches!(reply,Err(code) if code!="method_failed" && code!="malformed_result");
            if replies.send(reply).is_err() || fatal {
                break;
            }
        }
    }
}

fn session(mut server: Server, deadline: Instant) -> Option<[Reply; 3]> {
    let rpc = Rpc {
        input: server.child.stdin.take()?,
        output: BufReader::new(server.child.stdout.take()?),
        deadline,
    };
    // A blocked pipe write (including a response to an unsolicited server
    // request) must not hold up usage capture. Only four messages can be sent.
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::Builder::new()
        .name("quota-rpc".into())
        .spawn(move || rpc.run(tx))
        .ok()?;
    let recv = || {
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|e| {
                Err(match e {
                    RecvTimeoutError::Timeout => "timeout",
                    RecvTimeoutError::Disconnected => "process_exited",
                })
            })
    };
    let responses = recv().ok().map(|_| std::array::from_fn(|_| recv()));
    drop(server);
    // Don't wait indefinitely if a detached grandchild inherited a pipe.
    if worker.is_finished() {
        let _ = worker.join();
    }
    responses
}

pub(crate) fn probe(home: &Path) -> Readout {
    probe_from(home, candidates())
}

pub(crate) fn probe_from(
    home: &Path,
    candidates: impl IntoIterator<Item = std::ffi::OsString>,
) -> Readout {
    let timestamp = model::stamp(Utc::now());
    let deadline = Instant::now() + Duration::from_secs(8);
    for exe in candidates {
        if Instant::now() >= deadline {
            break;
        }
        let Ok(server) = Server::spawn(exe, home) else {
            continue;
        };
        let Some(replies) = session(server, deadline) else {
            continue;
        };
        let mut errors = Vec::new();
        for (method, result) in METHODS.iter().zip(&replies) {
            if let Err(code) = result {
                errors.push(format!("{method}:{code}"));
            }
        }
        let [account, limits, usage] = replies.map(Result::unwrap_or_default);
        let plan =
            model::identifier(account["account"]["planType"].as_str().unwrap_or("")).to_owned();
        let lifetime = model::integer(&usage["summary"]["lifetimeTokens"]);
        let points = model::observations(&limits, &timestamp, &plan);
        if points.is_empty() {
            errors.push("quota_unavailable".into());
        }
        return Readout {
            timestamp,
            plan,
            points,
            lifetime,
            credits: Credits::read(&limits),
            diagnostics: errors.join(";"),
        };
    }
    Readout {
        timestamp,
        plan: String::new(),
        points: vec![],
        lifetime: None,
        credits: Credits::read(&Value::Null),
        diagnostics: "probe_unavailable".into(),
    }
}

#[cfg(all(test, unix))]
#[test]
fn blocked_final_method_preserves_completed_read_and_reaps_child() -> anyhow::Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};
    let root = tempfile::tempdir()?;
    let fixture = root.path().join("fake");
    fs::write(
        &fixture,
        r#"#!/bin/sh
while IFS= read -r request; do
    case "$request" in
        *'"id":1'*) echo '{"id":1,"result":{}}' ;;
        *'"id":2'*) echo '{"id":2,"result":{}}' ;;
        *'"id":3'*) echo '{"id":3,"result":{"test":true}}' ;;
        *'"id":4'*) IFS= read -r blocked ;;
    esac
done
"#,
    )?;
    fs::set_permissions(&fixture, fs::Permissions::from_mode(0o700))?;
    let server = Server::spawn(fixture.into_os_string(), root.path())?;
    let pid = server.child.id();
    let deadline = Instant::now() + Duration::from_millis(500);
    let [_, limits, usage] = session(server, deadline).unwrap();
    assert_eq!(limits.unwrap()["test"], true);
    assert_eq!(usage.unwrap_err(), "timeout");
    assert!(Instant::now() < deadline + Duration::from_secs(2));
    // SAFETY: signal zero checks existence without delivering a signal.
    assert_eq!(unsafe { libc::kill(pid as i32, 0) }, -1);
    Ok(())
}
