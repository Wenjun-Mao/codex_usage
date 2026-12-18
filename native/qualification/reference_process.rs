//! Test-only Python launcher for isolated, optional differential tests.
use std::{ffi::OsString, path::Path, process::Command};

pub fn isolated(home: &Path, temp: &Path, interpreter: Option<OsString>) -> Command {
    let executable = interpreter.unwrap_or_else(|| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .unwrap()
            .join(if cfg!(windows) {
                ".venv/Scripts/python.exe"
            } else {
                ".venv/bin/python"
            })
            .into_os_string()
    });
    let mut command = Command::new(executable);
    command
        .env_clear()
        .env("HOME", home)
        .env("TMPDIR", temp)
        .args(["-X", "utf8"]);
    // CPython imports Winsock even in offline runs. Supply its system path,
    // but never inherit the real user profile, plugin settings or services.
    #[cfg(windows)]
    command
        .env("SystemRoot", std::env::var_os("SystemRoot").unwrap())
        .env("USERPROFILE", home)
        .env("APPDATA", home)
        .env("LOCALAPPDATA", home)
        .env("TEMP", temp)
        .env("TMP", temp);
    command
}
