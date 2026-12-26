//! One-shot, offline private dashboard worker.
mod paths;
#[cfg(all(
    feature = "private-dashboard",
    any(target_os = "macos", target_os = "linux")
))]
mod private;
#[cfg(all(
    feature = "private-dashboard",
    any(target_os = "macos", target_os = "linux")
))]
pub use private::run_private;
mod protocol;
mod snapshot;
#[cfg(test)]
mod snapshot_tests;

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use paths::Sandbox;
use protocol::{Operation, Request, Route};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::{Path, PathBuf},
};
use usage_agent::ApiError;
use usage_dashboard::Dashboard;
use usage_query::first;

/// argv is [worker, absolute_state_directory, optional_absolute_source].
/// Consume one request and write exactly one JSON response on success.
pub fn run(args: Vec<OsString>) -> Result<i32> {
    ensure!(
        matches!(args.len(), 2 | 3),
        "expected state directory and optional ledger"
    );
    let root = match usage_profile::Sandbox::explicit()? {
        Some(p) => p.root().to_owned(),
        None => PathBuf::from(
            std::env::var_os("CODEX_USAGE_NATIVE_SANDBOX").context("missing review sandbox")?,
        ),
    };
    let sandbox = Sandbox::new(root)?;
    let state = Path::new(&args[1]);
    let source = args.get(2).map(Path::new);
    let request = Request::read(io::stdin().lock())?;
    let response = dispatch(&sandbox, state, source, request, Utc::now())?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    serde_json::to_writer(&mut out, &response)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(0)
}

fn inspect(path: &Path, projects: bool, now: DateTime<Utc>) -> Result<Value> {
    let db = usage_ledger::open_reader(path)?;
    let tx = db.unchecked_transaction()?;
    if !projects {
        return usage_dashboard::status(&tx, now);
    }
    let mut inventory = usage_dashboard::projects(&tx, true)?;
    for entry in inventory
        .as_array_mut()
        .context("invalid project inventory")?
    {
        let project = entry.as_object_mut().context("invalid project")?;
        project.retain(|key, _| matches!(key.as_str(), "project_key" | "project_label"));
        ensure!(
            project.len() == 2 && project.values().all(Value::is_string),
            "invalid project"
        );
    }
    Ok(inventory)
}

fn dispatch(
    sandbox: &Sandbox,
    state: &Path,
    source: Option<&Path>,
    request: Request,
    now: DateTime<Utc>,
) -> Result<Value> {
    let home = sandbox.home(state, &request.generation)?;
    if let Some(source) = source {
        ensure!(
            !sandbox.within(source)?.starts_with(&home.path),
            "source and review snapshot must be separate"
        );
    }
    match request.operation {
        Operation::Backup { prior } => {
            ensure!(home.mac, "only the Mac snapshot uses direct backup");
            let path = sandbox.checked(source.context("missing backup source")?)?;
            snapshot::backup(&path, &home.path, prior.as_ref())
        }
        Operation::CaptureReceipt => snapshot::receipt(&sandbox.database(&home)?),
        Operation::Query { path } => {
            let route = Route::parse(&path, home.combined)?;
            let db = sandbox.database(&home)?;
            serve(&db, route, now, &Value::Null).or_else(expired)
        }
    }
}

fn serve(db: &Path, route: Route, now: DateTime<Utc>, project_group: &Value) -> Result<Value> {
    // A retained copy can predate dashboard tracking. Validate/repair its
    // ledger triggers before pinning evidence, never on the backup source.
    if matches!(route, Route::Report(_) | Route::Shared(_)) {
        ensure!(db.metadata()?.len() != 0, "empty snapshot database");
        drop(usage_ledger::open_writer(db)?);
    }
    match route {
        Route::Status => inspect(db, false, now),
        Route::Projects => inspect(db, true, now),
        Route::Report(q) => Dashboard::default().web_report(
            db,
            &json!({"timezone":"America/Toronto","theme":"auto","auto_project_transitions":true,
                    "project_group":project_group}),
            &q,
            now,
        ),
        Route::Shared(q) => Dashboard::default().shared_allowance(
            db,
            first(&q, "allowance_history").unwrap_or("deferred"),
            first(&q, "allowance_action"),
            now,
        ),
    }
}

fn expired(error: anyhow::Error) -> Result<Value> {
    let code = error
        .downcast_ref::<ApiError>()
        .filter(|e| e.status() == 409)
        .and_then(ApiError::code);
    match code {
        Some("breakdown_scope_expired" | "allowance_scope_expired") => {
            Ok(json!({"scope_error":code}))
        }
        _ => Err(error),
    }
}
