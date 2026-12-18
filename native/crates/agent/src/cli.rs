use crate::{Backend, owner, runtime, selection::Selection, service, settings};
use anyhow::{Result, ensure};
use clap::{ArgGroup, Parser};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::PathBuf,
};

#[derive(Parser)]
#[command(
    name = "codex-usage-agent",
    about = "Private Codex Usage companion collector."
)]
#[command(group(ArgGroup::new("control").args([
    "sqlite_runtime", "uninstall_service", "service_status", "set_codex_home", "reset_local_data"
])))]
#[command(group(ArgGroup::new("runtime").multiple(true).conflicts_with("control").args([
    "background","port","parent_pid","launch_id","capture_once","capture_audit"
])))]
pub(crate) struct Args {
    #[arg(long, hide = true)]
    pub background: bool,
    #[arg(long, hide = true)]
    pub port: Option<u16>,
    #[arg(long, hide=true, value_parser=clap::value_parser!(i32).range(1..))]
    pub parent_pid: Option<i32>,
    #[arg(long, hide=true, requires="parent_pid", value_parser=launch_id)]
    pub launch_id: Option<String>,
    #[arg(long, hide = true)]
    settings_file: Option<PathBuf>,
    #[arg(long, hide = true)]
    pub capture_once: bool,
    #[arg(long, hide = true)]
    pub capture_audit: Option<PathBuf>,
    #[arg(long, hide = true)]
    sqlite_runtime: bool,
    #[arg(long, hide = true)]
    uninstall_service: bool,
    #[arg(long, hide = true)]
    service_status: bool,
    #[arg(long, hide = true)]
    set_codex_home: Option<PathBuf>,
    #[arg(long, hide = true, conflicts_with_all = ["service_status", "sqlite_runtime", "reset_local_data"])]
    expected_codex_home: Option<PathBuf>,
    #[arg(long, hide = true)]
    reset_local_data: bool,
    #[arg(long, hide = true, requires = "reset_local_data")]
    remove_settings: bool,
}

fn launch_id(raw: &str) -> Result<String, &'static str> {
    if raw.len() == 48
        && raw
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        Ok(raw.into())
    } else {
        Err("launch ID must be exactly 48 lowercase hexadecimal characters")
    }
}

/// Route control replies independently of the host's own stdout protocol.
pub fn run_with_output(
    backend: impl Backend,
    argv: Vec<OsString>,
    mut writer: impl Write,
) -> Result<i32> {
    let mut output = |value: Value| -> Result<i32> {
        writeln!(writer, "{value}")?;
        Ok(0)
    };
    let mut args = match Args::try_parse_from(argv) {
        Ok(args) => args,
        Err(error) => {
            error.print()?;
            return Ok(error.exit_code());
        }
    };
    if args.sqlite_runtime {
        let mut identity = usage_ledger::identity()?;
        identity["collector_version"] = json!(env!("CARGO_PKG_VERSION"));
        identity["managed_rollout"] = json!(backend.managed_rollout());
        return output(identity);
    }

    let managed = backend.managed_rollout();
    let path = settings::path(args.settings_file.take(), managed)?;
    backend.admit_settings(&path)?;
    // Registration belongs to the OS account. A moved home must not prevent
    // the supervisor from checking or retiring a recognized old service.
    if managed
        && (args.service_status || (args.uninstall_service && args.expected_codex_home.is_none()))
    {
        return output(service::control(&backend, args.uninstall_service)?);
    }
    let (mut settings, selection) = Selection::load(
        &path,
        args.expected_codex_home.as_deref(),
        args.set_codex_home.as_deref(),
        managed,
    )?;
    if managed && args.uninstall_service {
        let _guard = selection.lock(&backend, &path)?;
        return output(service::control(&backend, true)?);
    }
    if args.reset_local_data && args.remove_settings {
        let home = &settings.codex_home;
        backend.admit(home, &path)?;
        if home
            .symlink_metadata()
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        {
            return output(owner::reset_detached(&backend, &settings, &path)?);
        }
    }
    let home = settings.admitted_home(&backend, &path)?;
    if args.set_codex_home.is_some() {
        settings::validate_sessions(&home)?;
        selection.change(&backend, &path, &settings)?;
        return output(json!({"codex_home":home}));
    }
    if args.service_status || args.uninstall_service {
        return output(service::control(&backend, args.uninstall_service)?);
    }
    if args.reset_local_data {
        if managed && !home.join(".codex-usage").try_exists()? {
            settings::validate_sessions(&home)?;
        }
        return output(owner::reset(
            &home,
            args.remove_settings.then_some(path.as_path()),
        )?);
    }
    settings::validate_sessions(&home)?;
    if let Some(audit) = args.capture_audit.as_mut() {
        *audit = settings::absolute(audit, managed)?;
        if managed {
            usage_profile::managed::audit(audit, &path, &home)?;
        }
        ensure!(
            audit.parent() == path.parent()
                && audit
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
                && audit != &path
                && !audit.starts_with(&home),
            "audit output must be a new file beside settings and outside CODEX_HOME"
        );
        ensure!(audit.to_str().is_some(), "audit path must be UTF-8");
    }
    runtime::start(backend, args, settings, path, selection)
}
