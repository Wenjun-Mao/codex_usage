use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(15);
pub const ID: &str = "11111111-1111-4111-8111-111111111111";
pub const PAGE: &str = "22222222-2222-4222-8222-222222222222";

pub struct Profile {
    pub root: PathBuf,
    pub home: PathBuf,
    pub db: PathBuf,
    pub descriptor: PathBuf,
    _owned: tempfile::TempDir,
}

impl Profile {
    pub fn new() -> Result<Self> {
        let owned = tempfile::tempdir()?;
        let root = usage_profile::canonical(owned.path())?;
        let marker = root.join(".codex-usage-sandbox");
        fs::write(&marker, b"codex-usage-test-v1\n")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
            fs::set_permissions(&marker, fs::Permissions::from_mode(0o600))?;
        }
        let home = root.join("home");
        fs::create_dir_all(home.join("sessions"))?;
        fs::create_dir_all(root.join("settings"))?;
        fs::write(root.join("settings/settings.json"),json!({"codex_home":home,"schema_version":1,"timezone":"America/Toronto","capture_interval_minutes":null}).to_string())?;
        Ok(Self {
            root,
            db: home.join(".codex-usage/usage-ledger.sqlite3"),
            descriptor: home.join(".codex-usage/agent.json"),
            home,
            _owned: owned,
        })
    }

    pub fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_codex-usage-agent"));
        cmd.env_clear()
            .current_dir(&self.root)
            .env("CODEX_USAGE_NATIVE_SANDBOX", &self.root)
            .env("CODEX_USAGE_DATA_DIR", self.root.join("settings"))
            .env("CODEX_HOME", &self.home)
            .env("CODEX_USAGE_TEST_TRACE", "1")
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .stdin(Stdio::null());
        #[cfg(windows)]
        for key in ["SystemRoot", "WINDIR", "TEMP", "TMP"] {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        cmd
    }

    pub fn start(&self) -> Result<Server> {
        let child = self
            .command()
            .args([
                "--parent-pid",
                &std::process::id().to_string(),
                "--launch-id",
                &"c".repeat(48),
            ])
            .spawn()?;
        let mut server = Server {
            child,
            port: 0,
            token: String::new(),
        };
        let start = Instant::now();
        loop {
            ensure!(
                server.child.try_wait()?.is_none(),
                "native collector exited"
            );
            ensure!(start.elapsed() < WAIT, "startup timeout");
            if let Ok(contents) = fs::read(&self.descriptor) {
                let d: Value = serde_json::from_slice(&contents)?;
                ensure!(d["pid"] == server.child.id(), "different owner");
                server.port = u16::try_from(d["port"].as_u64().context("port")?)?;
                server.token = d["token"].as_str().context("token")?.to_owned();
                let status = server.get("/v1/status")?;
                if status["capture_running"] == false {
                    ensure!(
                        status["last_capture_outcome"] == "success",
                        "startup capture failed: {}",
                        status["last_capture_error"]
                    );
                    break;
                }
            }
            thread::sleep(Duration::from_millis(25));
        }
        Ok(server)
    }

    pub fn file(&self, page: bool) -> PathBuf {
        let suffix = if page {
            format!("_{PAGE}")
        } else {
            String::new()
        };
        self.home
            .join("sessions")
            .join(format!("rollout-2026-12-17T12-00-00-{ID}{suffix}.jsonl"))
    }

    pub fn total(&self) -> Result<i64> {
        let db = usage_ledger::open_reader(&self.db)?;
        Ok(db.query_row("select coalesce(sum(total_tokens),0) from ledger_usage_events join ledger_generations using(generation_id) where status='trusted'",[],|r|r.get(0))?)
    }
}

pub struct Server {
    child: Child,
    port: u16,
    token: String,
}

impl Server {
    pub fn request(&self, path: &str, body: Option<Value>) -> Result<(u16, Value)> {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port))?;
        stream.set_read_timeout(Some(WAIT))?;
        let method = if body.is_some() { "POST" } else { "GET" };
        let content = body.map(|v| v.to_string()).unwrap_or_default();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{content}",
            self.port,
            self.token,
            content.len()
        )?;
        let mut response = String::new();
        stream.read_to_string(&mut response)?;
        let (header, data) = response.split_once("\r\n\r\n").context("HTTP response")?;
        ensure!(
            header.contains("Cache-Control: no-store"),
            "cached private response"
        );
        Ok((
            header
                .split_whitespace()
                .nth(1)
                .context("status")?
                .parse()?,
            serde_json::from_str(data)?,
        ))
    }

    pub fn get(&self, path: &str) -> Result<Value> {
        let (status, reply) = self.request(path, None)?;
        ensure!(status == 200, "GET {path}: {status} {}", reply["error"]);
        Ok(reply)
    }

    pub fn post(&self, path: &str, body: Value) -> Result<Value> {
        let (status, reply) = self.request(path, Some(body))?;
        ensure!(status == 200, "POST {path}: {status} {}", reply["error"]);
        Ok(reply)
    }

    pub fn stop(mut self) -> Result<()> {
        ensure!(
            self.request("/v1/shutdown", Some(json!({})))?.0 == 202,
            "shutdown refused"
        );
        let start = Instant::now();
        while self.child.try_wait()?.is_none() {
            ensure!(start.elapsed() < WAIT, "shutdown timeout");
            thread::sleep(Duration::from_millis(20));
        }
        ensure!(self.child.wait()?.success(), "shutdown failed");
        Ok(())
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
