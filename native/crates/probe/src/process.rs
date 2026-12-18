//! Own only the app server tree started for this probe.
#[cfg(windows)]
mod first_run;
#[cfg(all(windows, test))]
mod job_tests;

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::{Child, Command, Stdio};

pub(crate) struct Server {
    pub child: Child,
    #[cfg(windows)]
    job: windows_sys::Win32::Foundation::HANDLE,
}

impl Server {
    pub fn spawn(exe: OsString, home: &Path) -> io::Result<Self> {
        let mut cmd = Command::new(exe);
        cmd.args(["app-server", "--stdio"])
            .env("CODEX_HOME", std::path::absolute(home)?)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        #[cfg(windows)]
        {
            let mut server = Self::suspended(cmd)?;
            server.attach_job()?;
            first_run::start(&server.child)?;
            Ok(server)
        }
        #[cfg(not(windows))]
        Ok(Self {
            child: cmd.spawn()?,
        })
    }

    #[cfg(windows)]
    fn suspended(mut cmd: Command) -> io::Result<Self> {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_SUSPENDED};

        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_SUSPENDED);
        Ok(Self {
            child: cmd.spawn()?,
            job: std::ptr::null_mut(),
        })
    }

    #[cfg(windows)]
    fn attach_job(&mut self) -> io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::*;
        // SAFETY: we own both handles, the limits structure lives through
        // SetInformationJobObject, and Drop closes the job on any failure.
        unsafe {
            self.job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if self.job.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                self.job,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&limits) as u32,
            ) == 0
                || AssignProcessToJobObject(self.job, self.child.as_raw_handle()) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        #[cfg(unix)]
        // SAFETY: process_group(0) made our unreaped child's PID its PGID.
        unsafe {
            libc::killpg(self.child.id() as libc::pid_t, libc::SIGKILL);
        }
        #[cfg(windows)]
        if !self.job.is_null() {
            // SAFETY: this is the only owner of the job handle.
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.job);
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
