//! Private saved-capture transport. No path, profile or subcommand dispatch
//! is shared with the standalone and sandbox tools.
#[cfg(any(windows, test))]
mod acl;
mod storage;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod windows;

use crate::{saved, wire};
use anyhow::{Context, Result, ensure};
use std::env;
#[cfg(unix)]
use std::path::PathBuf;

#[cfg(unix)]
fn account_home() -> Result<PathBuf> {
    use std::{ffi::CStr, mem::MaybeUninit, os::unix::ffi::OsStrExt, ptr};

    let mut entry = MaybeUninit::<libc::passwd>::uninit();
    let mut found = ptr::null_mut();
    let mut buf = vec![0u8; 65536];
    // SAFETY: getpwuid_r borrows the provided buffers. Only use the entry
    // on success, copying pw_dir before dropping its backing buffer.
    unsafe {
        let uid = libc::getuid();
        ensure!(
            libc::geteuid() == uid && libc::getegid() == libc::getgid(),
            "unexpected privilege change"
        );
        let rc = libc::getpwuid_r(
            uid,
            entry.as_mut_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
            &mut found,
        );
        ensure!(rc == 0 && found == entry.as_mut_ptr(), "unknown account");
        let entry = entry.assume_init();
        ensure!(!entry.pw_dir.is_null(), "missing account home");
        let dir = CStr::from_ptr(entry.pw_dir);
        Ok(std::ffi::OsStr::from_bytes(dir.to_bytes()).into())
    }
}

#[cfg(windows)]
use windows::account_home;

fn read() -> Result<wire::Export> {
    for (key, _) in env::vars_os() {
        let name = key.to_string_lossy().to_ascii_uppercase();
        ensure!(
            !name.starts_with("CODEX_USAGE_")
                && !matches!(name.as_str(), "CODEX_HOME" | "CODEX_CLI_PATH"),
            "unexpected selector"
        );
    }
    let account = account_home()?;
    let primary = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    ensure!(
        env::var_os(primary).context("missing account home")? == account.as_os_str()
            && ["HOME", "USERPROFILE"]
                .iter()
                .all(|name| env::var_os(name).is_none_or(|p| p == account.as_os_str())),
        "unexpected account home"
    );
    ensure!(
        usage_profile::managed::user_root()? == account,
        "invalid account home"
    );
    storage::read(&account)
}

/// The dedicated executable accepts exactly one request and has no fallback.
pub fn run() -> Result<()> {
    ensure!(
        env::args_os().skip(1).eq(["export", "--saved", "--gzip"]),
        "invalid request"
    );
    saved::send_with(|| usage_ledger::read_after_capture(read))?;
    Ok(())
}
