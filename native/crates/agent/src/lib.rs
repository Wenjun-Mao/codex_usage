//! Owner-bound, authenticated, loopback-only Codex Usage collector.
//!
//! The shell owns health, settings, service and shutdown. A health probe
//! calls `GET /v1/status`; the backend supplies capabilities and ledger fields.
//! All other data routes use their original method and path, including
//! companion health, job identifiers and cancellation. Return a JSON object,
//! not an envelope. Use [ApiError] for client-visible failures.
//!
//! A capture is always an internal `POST /v1/capture`. The shell supplies
//! `request_kind` (startup, scheduled, manual, catch-up, wake-catch-up,
//! watcher-recovery or baseline), `preferred_paths` (dirty hints only), and
//! optional CLI `audit_path`. The backend owns audit production. Return
//! `outcome: "success"` or a failed capture object. An explicit
//! `baseline_pending: true` on success requests a further bounded slice; it
//! is stripped from the public payload, as are `image_backlog` and
//! `audio_backlog` for independent idle work. Never infer continuation
//! from incomplete coverage alone. Capture-once stops after startup.
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
};

use anyhow::Result;
use serde_json::Value;

mod api;
mod cli;
mod error;
mod http;
mod maintenance;
mod owner;
mod private;
mod runtime;
mod schedule;
mod selection;
mod service;
mod settings;
mod watcher;

pub use cli::run_with_output;
pub use error::ApiError;

pub trait Backend: Send + Sync + 'static {
    /// Only a production collector adopts the user's ledger. Independent
    /// profiles and compatibility fixtures retain the original writer contract.
    fn managed_rollout(&self) -> bool {
        false
    }

    fn admit_settings(&self, _path: &Path) -> Result<()> {
        Ok(())
    }

    /// Must reject unqualified homes and settings paths. Called before opening
    /// home state, and again before publishing settings.
    fn admit(&self, home: &Path, settings_path: &Path) -> Result<()>;

    /// Return the complete wire payload. Only ApiError is safe to expose.
    /// Reads can run concurrently with each other and the single capture.
    fn handle(&self, req: Request) -> Result<Value>;

    /// Continue a proven image backlog between automatic captures. The same
    /// worker serializes this with capture, never with an external HTTP route.
    fn resume_images(&self, _home: &Path) -> Result<bool> {
        Ok(false)
    }

    /// Spend at most `budget` bytes on Sound recovery. Poll `should_yield`
    /// between chunks and return true only for a runnable continuation.
    fn resume_audio(
        &self,
        _home: &Path,
        _budget: u64,
        _should_yield: &dyn Fn() -> bool,
    ) -> Result<bool> {
        Ok(false)
    }

    /// Signal cancellation and drain owned background work. May run while
    /// in-flight calls finish; the collector retains its lock until they exit.
    fn stop(&self) {}

    /// Service registration is per OS account, not per CODEX_HOME. Admitting
    /// a disposable home must never grant access to that account's registry.
    fn allow_host_services(&self) -> bool {
        false
    }
}

/// An authenticated data operation or a collector-scheduled capture.
#[derive(Clone)]
pub struct Request {
    pub method: String,
    pub path: String,
    /// Form-decoded, preserving blank values and order within repeated keys.
    pub query: BTreeMap<String, Vec<String>>,
    pub body: Value,
    pub home: PathBuf,
    /// Validated, schema-v1 snapshot at dispatch time.
    pub settings: Value,
}

/// Includes argv[0]. Never calls process::exit.
pub fn run(backend: impl Backend, args: Vec<OsString>) -> Result<i32> {
    run_with_output(backend, args, std::io::stdout())
}
