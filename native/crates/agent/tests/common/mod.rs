#![allow(dead_code)]

use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use usage_agent::{ApiError, Backend, Request};

// Raw CLI writes bypass libtest's capture and can split a test result line.
pub fn run_control(backend: impl Backend, args: Vec<OsString>) -> Result<i32> {
    let mut reply = Vec::new();
    let result = usage_agent::run_with_output(backend, args, &mut reply)?;
    if !reply.is_empty() {
        ensure!(serde_json::from_slice::<Value>(&reply)?.is_object());
    }
    Ok(result)
}

pub struct Recorder {
    root: PathBuf,
    pub calls: Mutex<Vec<Request>>,
    pub stopped: AtomicBool,
    pub blocked: Mutex<bool>,
    pub fail: AtomicBool,
    pub baseline: AtomicBool,
    pub allowed: AtomicBool,
    pub admissions: AtomicUsize,
    pub wait: Condvar,
}

pub struct Local(pub Arc<Recorder>);
impl Backend for Local {
    fn admit(&self, home: &Path, path: &Path) -> Result<()> {
        self.0.admissions.fetch_add(1, Ordering::SeqCst);
        ensure!(
            self.0.allowed.load(Ordering::SeqCst)
                && home == self.0.root.join("home")
                && path.starts_with(&self.0.root),
            "denied test admission"
        );
        Ok(())
    }
    fn stop(&self) {
        self.0.stopped.store(true, Ordering::SeqCst);
        self.0.release();
    }
    fn handle(&self, req: Request) -> Result<Value> {
        let path = req.path.clone();
        let query = req.query.clone();
        let body = req.body.clone();
        let settings = req.settings.clone();
        self.0.calls.lock().unwrap().push(req);
        match path.as_str() {
            "/v1/status" => Ok(json!({"capabilities":["custom-report-range"],
                "ledger_revision":22,"coverage":{},"api_version":-1,"dirty_paths":-1})),
            "/v1/capture" => {
                let blocked = self.0.blocked.lock().unwrap();
                let (_guard, timeout) = self
                    .0
                    .wait
                    .wait_timeout_while(blocked, Duration::from_secs(10), |b| *b)
                    .unwrap();
                ensure!(!timeout.timed_out(), "capture blocked");
                Ok(json!({
                    "outcome":if self.0.fail.load(Ordering::SeqCst) {"failed"} else {"success"},
                    "request_kind":body["request_kind"],
                    "baseline_pending":self.0.baseline.swap(false,Ordering::SeqCst)
                }))
            }
            "/v1/report" if query.contains_key("bad") => {
                Err(ApiError::bad_request("unissued").into())
            }
            "/v1/report" if query.contains_key("stale") => Err(anyhow::Error::new(
                ApiError::conflict(&query["stale"][0], "expired"),
            )
            .context("private detail")),
            "/v1/companion/query" if body["kind"] == "private" => anyhow::bail!("SECRET"),
            "/v1/companion/query" => Err(ApiError::companion("selection_expired").into()),
            _ => Ok(json!({"path":path,"query":query,"body":body,"theme":settings["theme"]})),
        }
    }
}

impl Recorder {
    pub fn new(root: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            root,
            calls: Default::default(),
            stopped: Default::default(),
            blocked: Default::default(),
            fail: Default::default(),
            baseline: Default::default(),
            allowed: AtomicBool::new(true),
            admissions: Default::default(),
            wait: Default::default(),
        })
    }
    pub fn release(&self) {
        *self.blocked.lock().unwrap() = false;
        self.wait.notify_all();
    }
    pub fn captures(&self) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|req| req.path == "/v1/capture")
            .map(|req| req.body.clone())
            .collect()
    }
}

pub struct Fixture {
    pub backend: Arc<Recorder>,
    pub home: PathBuf,
    pub settings: PathBuf,
    pub descriptor: PathBuf,
    pub _dir: tempfile::TempDir,
}

impl Fixture {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        #[cfg(windows)]
        let root = dunce::simplified(&root).to_owned();
        let home = root.join("home");
        fs::create_dir_all(home.join("sessions")).unwrap();
        let settings = root.join("config/settings.json");
        fs::create_dir_all(settings.parent().unwrap()).unwrap();
        fs::write(
            &settings,
            json!({"schema_version":1,"codex_home":home,
            "capture_interval_minutes":null,"transfer_folder":"unused","onboarding_complete":true})
            .to_string(),
        )
        .unwrap();
        let descriptor = home.join(".codex-usage/agent.json");
        Self {
            backend: Recorder::new(root),
            home,
            settings,
            descriptor,
            _dir: dir,
        }
    }

    pub fn args(&self, extra: &[&str]) -> Vec<OsString> {
        let mut args = vec![
            "agent".into(),
            "--settings-file".into(),
            self.settings.as_os_str().into(),
        ];
        args.extend(extra.iter().map(OsString::from));
        args
    }

    pub fn run(&self, extra: &[&str]) -> Result<i32> {
        run_control(Local(self.backend.clone()), self.args(extra))
    }

    pub fn launch(&self, extra: &[&str]) -> Running {
        self.launch_with(extra, Local(self.backend.clone()))
    }

    pub fn launch_with(&self, extra: &[&str], backend: impl Backend) -> Running {
        let args = self.args(extra);
        let handle = thread::spawn(move || usage_agent::run(backend, args));
        until(|| self.descriptor.exists() || handle.is_finished());
        if handle.is_finished() {
            panic!("collector exited early: {:?}", handle.join())
        }
        let descriptor = read(&self.descriptor);
        Running {
            descriptor,
            handle: Some(handle),
            backend: self.backend.clone(),
        }
    }
}

pub fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

pub fn until(mut ready: impl FnMut() -> bool) {
    let limit = Instant::now() + Duration::from_secs(8);
    while !ready() {
        assert!(Instant::now() < limit, "timed out");
        thread::sleep(Duration::from_millis(15));
    }
}

pub struct Running {
    pub descriptor: Value,
    pub handle: Option<JoinHandle<Result<i32>>>,
    pub backend: Arc<Recorder>,
}
impl Running {
    pub fn connect(&self) -> Wire {
        Wire::new(&self.descriptor)
    }
    pub fn stop(mut self) {
        assert_eq!(
            self.connect().post("/v1/shutdown", json!({})),
            (202, json!({"stopping":true}))
        );
        self.join()
    }
    pub fn join(&mut self) {
        until(|| self.handle.as_ref().unwrap().is_finished());
        assert_eq!(self.handle.take().unwrap().join().unwrap().unwrap(), 0);
        assert!(self.backend.stopped.load(Ordering::SeqCst))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            self.backend.release();
            if !handle.is_finished() {
                let descriptor = &self.descriptor;
                let _ = std::panic::catch_unwind(|| {
                    Wire::new(descriptor).post("/v1/shutdown", json!({}))
                });
            }
            let _ = handle.join();
        }
    }
}

pub struct Wire {
    pub io: BufReader<TcpStream>,
    pub token: String,
    pub port: u16,
}
impl Wire {
    pub fn new(descriptor: &Value) -> Self {
        let port = descriptor["port"].as_u64().unwrap() as u16;
        let socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        Self {
            io: BufReader::new(socket),
            port,
            token: descriptor["token"].as_str().unwrap().into(),
        }
    }
    pub fn get(&mut self, path: &str) -> (u16, Value) {
        self.request("GET", path, "")
    }
    pub fn post(&mut self, path: &str, payload: Value) -> (u16, Value) {
        self.request("POST", path, &payload.to_string())
    }
    pub fn request(&mut self, method: &str, path: &str, payload: &str) -> (u16, Value) {
        self.raw(&format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\n\r\n{payload}",self.port,self.token,payload.len()))
    }
    pub fn raw(&mut self, request: &str) -> (u16, Value) {
        self.io.get_mut().write_all(request.as_bytes()).unwrap();
        self.response()
    }
    pub fn response(&mut self) -> (u16, Value) {
        let mut line = String::new();
        self.io.read_line(&mut line).unwrap();
        let code = line.split_whitespace().nth(1).unwrap().parse().unwrap();
        let mut len = None;
        let mut private = false;
        let mut nosniff = false;
        loop {
            line.clear();
            assert_ne!(self.io.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.strip_prefix("Content-Length: ") {
                len = Some(value.trim().parse().unwrap());
            }
            private |= line.trim() == "Cache-Control: no-store";
            nosniff |= line.trim() == "X-Content-Type-Options: nosniff";
        }
        assert!(private && nosniff);
        let mut bytes = vec![0; len.unwrap()];
        self.io.read_exact(&mut bytes).unwrap();
        (code, serde_json::from_slice(&bytes).unwrap())
    }
}
