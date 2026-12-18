use crate::Backend;
use anyhow::{Result, ensure};
use serde_json::{Value, json};

#[cfg(any(target_os = "macos", test))]
#[path = "launch_agent.rs"]
mod mac;
#[cfg(any(windows, test))]
#[path = "scheduled_task.rs"]
mod task;

fn status(supported: bool, installed: bool, recognized: bool, detail: &str) -> Value {
    json!({"supported":supported,"installed":installed,"recognized":recognized,"detail":detail})
}

pub(crate) fn control(backend: &dyn Backend, uninstall: bool) -> Result<Value> {
    if !backend.allow_host_services() || !cfg!(any(target_os = "macos", windows)) {
        ensure!(!uninstall, "host service changes are disabled");
        return Ok(status(
            false,
            false,
            false,
            "Background capture is not supported here.",
        ));
    }
    #[cfg(target_os = "macos")]
    return mac::control(uninstall);
    #[cfg(windows)]
    return task::control(uninstall);
    #[cfg(not(any(target_os = "macos", windows)))]
    unreachable!()
}

#[cfg(any(target_os = "macos", windows, test))]
fn recognized(command: &str, args: &[&str]) -> bool {
    let exe = command
        .trim()
        .trim_matches('"')
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match exe.as_str() {
        "codex-usage-agent"
        | "codex-usage-agent.exe"
        | "codex-usage-agent-aarch64-apple-darwin"
        | "codex-usage-agent-x86_64-pc-windows-msvc.exe" => args == ["--background"],
        _ => {
            if args != ["-m", "codex_usage.agent_main", "--background"] {
                return false;
            }
            let name = exe.strip_suffix(".exe").unwrap_or(&exe);
            let Some(version) = name
                .strip_prefix("pythonw")
                .or_else(|| name.strip_prefix("python"))
            else {
                return false;
            };
            matches!(version, "" | "3")
                || version.strip_prefix("3.").is_some_and(|minor| {
                    !minor.is_empty() && minor.bytes().all(|c| c.is_ascii_digit())
                })
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
fn execute(cmd: &mut std::process::Command) -> Result<(bool, Vec<u8>)> {
    use std::{
        io::Read,
        process::Stdio,
        thread,
        time::{Duration, Instant},
    };
    let mut child = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let out = child.stdout.take().unwrap();
    const MAX: u64 = 8 * 1024 * 1024;
    let read = thread::spawn(move || {
        let mut bytes = Vec::new();
        out.take(MAX + 1).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > Duration::from_secs(15) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("service manager timed out; registration status unknown")
        }
        thread::sleep(Duration::from_millis(25));
    };
    let output = read
        .join()
        .map_err(|_| anyhow::anyhow!("service manager output unavailable"))??;
    ensure!(
        output.len() as u64 <= MAX,
        "service manager output too large"
    );
    Ok((status.success(), output))
}
