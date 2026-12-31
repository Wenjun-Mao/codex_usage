//! Windows only. Both generations are copies of this test binary.
use super::Server;
use std::{
    env, fs, io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
};

const FIXTURE: &str = "process::job_tests::immediate_descendant_dies_with_probe_job";
const ACTIVE: &str = "USAGE_PROBE_TEST_PROCESS";

fn fixture(root: &Path, step: &str) -> io::Result<Command> {
    let mut cmd = Command::new(env::current_exe()?);
    cmd.args(["--exact", FIXTURE])
        .current_dir(root)
        .env_clear()
        .env(ACTIVE, step)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for name in ["SYSTEMROOT", "WINDIR", "TEMP", "TMP"] {
        if let Some(v) = env::var_os(name) {
            cmd.env(name, v);
        }
    }
    Ok(cmd)
}

fn early_helper() -> io::Result<()> {
    match env::var(ACTIVE).as_deref() {
        Ok("child") => {
            let mut helper = fixture(&env::current_dir()?, "helper")?.spawn()?;
            let _ = helper.wait()?;
        }
        Ok("helper") => {
            fs::write("ready.tmp", std::process::id().to_string())?;
            fs::rename("ready.tmp", "ready")?;
            thread::sleep(Duration::from_secs(20));
        }
        _ => panic!("unknown subprocess role"),
    }
    Ok(())
}

#[test]
fn immediate_descendant_dies_with_probe_job() -> io::Result<()> {
    if env::var_os(ACTIVE).is_some() {
        assert_eq!(env::args().nth(1).as_deref(), Some("--exact"));
        return early_helper();
    }
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut server = Server::suspended(fixture(root, "child")?)?;
    server.attach_job()?;
    super::first_run::start(&server.child)?;
    let start = Instant::now();
    while !root.join("ready").exists() {
        assert!(start.elapsed() < Duration::from_secs(8));
        assert!(server.child.try_wait()?.is_none());
        thread::sleep(Duration::from_millis(20));
    }
    let pid = fs::read_to_string(root.join("ready"))?
        .parse::<u32>()
        .unwrap();
    // SAFETY: observe only the helper launched by this test, with no write access.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the newly opened handle stays alive for both waits.
    let helper = unsafe { OwnedHandle::from_raw_handle(handle) };
    let wait = |ms| unsafe { WaitForSingleObject(helper.as_raw_handle(), ms) };
    assert_eq!(wait(0), WAIT_TIMEOUT);
    drop(server);
    assert_eq!(wait(5_000), WAIT_OBJECT_0);
    Ok(())
}

#[test]
fn failure_before_assignment_cannot_start_helper() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut server = Server::suspended(fixture(tmp.path(), "child")?)?;
    assert!(server.child.try_wait()?.is_none());
    thread::sleep(Duration::from_millis(200));
    drop(server);
    assert!(!tmp.path().join("ready").exists());
    Ok(())
}
