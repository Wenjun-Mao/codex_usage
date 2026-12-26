//! One-shot worker for the private host. Unlike the disposable adapter it may
//! read one separately authorized live ledger. Only its own generations are
//! writable; the browser has no operation for supplying a filesystem path.
use crate::{
    expired,
    paths::{Home, LEDGER, Sandbox, valid_id},
    protocol::Route,
    serve, snapshot,
};
use anyhow::{Context, Result, ensure};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    version: u8,
    ledger: PathBuf,
    peers: [String; 2],
    sha256: String,
    #[serde(default)]
    fixture: bool,
    #[serde(default)]
    project_group: Value,
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case", deny_unknown_fields)]
enum Request {
    Health,
    Backup {
        generation: String,
        prior: Option<Value>,
    },
    CaptureReceipt {
        generation: String,
    },
    AudioStamp {
        generation: String,
    },
    Query {
        generation: String,
        path: String,
    },
    Merge {
        folder: String,
        name: String,
        mac: Option<String>,
    },
}

struct Worker {
    root: PathBuf,
    sandbox: Sandbox,
    state: PathBuf,
    pin: Pin,
}

fn check(path: &Path, mode: u32) -> Result<fs::Metadata> {
    let stat = path.symlink_metadata()?;
    // SAFETY: geteuid has no arguments or preconditions.
    let owner = unsafe { libc::geteuid() };
    ensure!(
        stat.uid() == owner
            && stat.mode() & 0o7777 == mode
            && ((mode == 0o700 && stat.is_dir()) || (stat.is_file() && stat.nlink() == 1))
            && path.canonicalize()?.as_os_str() == path.as_os_str(),
        "invalid worker path"
    );
    Ok(stat)
}

fn directory(path: &Path) -> Result<()> {
    ensure!(check(path, 0o700)?.is_dir(), "expected private directory");
    Ok(())
}

impl Worker {
    fn load(root: PathBuf, exe: &Path) -> Result<Self> {
        directory(&root)?;
        let config = root.join("native.json");
        let state = root.join("state");
        directory(&state)?;
        ensure!(
            exe == root.join("codex-usage-private")
                && check(exe, 0o700)?.is_file()
                && check(&config, 0o600)?.len() <= 16384,
            "invalid worker installation"
        );
        let pin: Pin = serde_json::from_slice(&fs::read(config)?)?;
        ensure!(
            pin.version == 1
                && pin.peers == usage_profile::peers::keys()?
                && pin.ledger.is_absolute()
                && !pin.ledger.starts_with(&state)
                && pin.ledger.file_name().is_some_and(|name| name == LEDGER)
                && pin.sha256 == format!("{:x}", Sha256::digest(fs::read(exe)?)),
            "wrong worker or source"
        );
        let sandbox = Sandbox::new(state.clone())?;
        Ok(Self {
            root,
            sandbox,
            state,
            pin,
        })
    }

    fn home(&self, name: &str) -> Result<Home> {
        let home = self.sandbox.home(&self.state, name)?;
        directory(&home.path)?;
        if !home.mac {
            directory(home.path.parent().context("missing fleet directory")?)?;
        }
        Ok(home)
    }

    fn database(&self, name: &str) -> Result<PathBuf> {
        let path = self.sandbox.database(&self.home(name)?)?;
        directory(path.parent().context("missing snapshot directory")?)?;
        check(&path, 0o600)?;
        Ok(path)
    }

    fn backup(&self, generation: &str, prior: Option<&Value>) -> Result<Value> {
        let home = self.home(generation)?;
        ensure!(home.mac, "expected a local generation");
        let source = &self.pin.ledger;
        let parent = source.parent().context("missing ledger directory")?;
        directory(parent)?;
        check(source, 0o600)?;
        if self.pin.fixture {
            ensure!(
                source
                    .with_file_name(usage_ledger::ROLLOUT_RECEIPT)
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == io::ErrorKind::NotFound),
                "cannot use live adoption as a fixture"
            );
        } else {
            ensure!(!source.starts_with(&self.root), "expected external ledger");
        }
        let result = usage_ledger::read_after_capture(|| {
            snapshot::backup_checked(source, &home.path, prior, |db| {
                if !self.pin.fixture {
                    usage_ledger::verify_managed_reader(db, source)?;
                }
                Ok(Some([
                    usage_fleet::audio_stamp(db)?,
                    usage_dashboard::coverage_stamp(db)?,
                ]))
            })
        })?;
        if result["unchanged"] != true {
            let path = self.database(generation)?;
            let reader = usage_ledger::open_reader(&path)?;
            let tx = reader.unchecked_transaction()?;
            ensure!(
                result["signature"][2] == usage_ledger::revision(&tx)?
                    && result["signature"][3] == usage_fleet::audio_stamp(&tx)?
                    && result["signature"][4] == usage_dashboard::coverage_stamp(&tx)?,
                "inconsistent backup"
            );
        }
        Ok(result)
    }

    fn merge(&self, folder: &str, name: &str, mac: Option<&str>) -> Result<Value> {
        ensure!(valid_id("fleet-", folder), "invalid staging generation");
        let stage = self.sandbox.checked(&self.state.join(folder))?;
        directory(&stage)?;
        let source = match mac {
            Some(local) => {
                ensure!(
                    name == "all" && valid_id("snapshot-", local),
                    "expected a local snapshot"
                );
                Some(self.database(local)?)
            }
            None => {
                ensure!(
                    self.pin.peers.iter().any(|peer| peer == name),
                    "invalid peer"
                );
                None
            }
        };
        let mut receipt = usage_fleet::merge_private(&self.state, &stage, name, source.as_deref())?;
        if receipt["overlap"] != true {
            let evidence = self.stamp(&format!("{folder}/{name}"))?;
            receipt["audioStamp"] = evidence["audioStamp"].clone();
            receipt["coverageStamp"] = evidence["coverageStamp"].clone();
        }
        Ok(receipt)
    }

    fn stamp(&self, generation: &str) -> Result<Value> {
        let reader = usage_ledger::open_reader(&self.database(generation)?)?;
        let tx = reader.unchecked_transaction()?;
        Ok(json!({"audioStamp":usage_fleet::audio_stamp(&tx)?,
            "coverageStamp":usage_dashboard::coverage_stamp(&tx)?}))
    }

    fn dispatch(&self, request: Request) -> Result<Value> {
        match request {
            Request::Health => Ok(json!({"ready": true, "version": env!("CARGO_PKG_VERSION")})),
            Request::Backup { generation, prior } => self.backup(&generation, prior.as_ref()),
            Request::CaptureReceipt { generation } => {
                snapshot::receipt(&self.database(&generation)?)
            }
            Request::AudioStamp { generation } => self.stamp(&generation),
            Request::Query { generation, path } => {
                let route = Route::parse(&path, self.home(&generation)?.combined)?;
                let db = self.database(&generation)?;
                serve(&db, route, Utc::now(), &self.pin.project_group).or_else(expired)
            }
            Request::Merge { folder, name, mac } => self.merge(&folder, &name, mac.as_deref()),
        }
    }
}

pub fn run_private() -> Result<()> {
    ensure!(env::args_os().len() == 1, "no worker arguments allowed");
    let worker = Worker::load(env::current_dir()?, &env::current_exe()?)?;
    let mut data = vec![];
    let limit = 256 * 1024;
    io::stdin().lock().take(limit + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "oversized worker request");
    let value = worker.dispatch(serde_json::from_slice(&data)?)?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    serde_json::to_writer(&mut out, &value)?;
    out.write_all(b"\n")?;
    Ok(out.flush()?)
}
