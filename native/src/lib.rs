//! The native Codex Usage backend.
mod backend;
mod capture;
mod metadata;
mod profile;

use anyhow::Result;
pub use backend::Collector;
use std::{ffi::OsString, process::ExitCode};
pub use usage_profile::Sandbox;

pub fn isolated(run: fn(Vec<OsString>) -> Result<i32>) -> Result<ExitCode> {
    let args = std::env::args_os().collect::<Vec<_>>();
    Sandbox::load()?;
    Ok(ExitCode::from(u8::try_from(run(args)?)?))
}
