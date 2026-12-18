//! Start the newly created probe child only after job ownership.
//! On the supported compiler floor Child has no stable primary thread handle.
use std::{io, mem::size_of};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_NO_MORE_FILES, GetLastError, HANDLE, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        },
        Threading::{
            GetProcessIdOfThread, OpenThread, ResumeThread, THREAD_QUERY_LIMITED_INFORMATION,
            THREAD_SUSPEND_RESUME,
        },
    },
};

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: only constructed from successfully acquired, owned handles.
        unsafe { CloseHandle(self.0) };
    }
}

fn unique_thread(child_id: u32) -> io::Result<u32> {
    // SAFETY: the snapshot is local to this call. Only the owner and ID
    // of an entry are inspected. No handles to other processes are opened.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snapshot = Handle(snapshot);
    let size = size_of::<THREADENTRY32>() as u32;
    let mut row = THREADENTRY32 {
        dwSize: size,
        ..Default::default()
    };
    // SAFETY: row is writable and initialized with its supported size.
    if unsafe { Thread32First(snapshot.0, &mut row) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut matched = None;
    loop {
        // ToolHelp may return fewer fields than this SDK defines.
        let owner_end = std::mem::offset_of!(THREADENTRY32, th32OwnerProcessID) + size_of::<u32>();
        if (row.dwSize as usize) < owner_end {
            return Err(io::Error::other("incomplete probe thread information"));
        }
        if row.th32OwnerProcessID == child_id && matched.replace(row.th32ThreadID).is_some() {
            return Err(io::Error::other("expected a single suspended probe thread"));
        }
        row.dwSize = size;
        // SAFETY: the snapshot is alive and row has the expected size.
        if unsafe { Thread32Next(snapshot.0, &mut row) } == 0 {
            // SAFETY: read this thread's last error before any other API call.
            if unsafe { GetLastError() } != ERROR_NO_MORE_FILES {
                return Err(io::Error::last_os_error());
            }
            return matched.ok_or_else(|| io::Error::other("suspended probe thread missing"));
        }
    }
}

pub(super) fn start(child: &std::process::Child) -> io::Result<()> {
    let id = child.id();
    let tid = unique_thread(id)?;
    // SAFETY: open only the matching ID, and recheck the handle's owner
    // before use. Child's process handle remains held for this entire call.
    let thread = unsafe {
        OpenThread(
            THREAD_QUERY_LIMITED_INFORMATION | THREAD_SUSPEND_RESUME,
            0,
            tid,
        )
    };
    if thread.is_null() {
        return Err(io::Error::last_os_error());
    }
    let thread = Handle(thread);
    // SAFETY: we hold the handle open and requested limited query access.
    if unsafe { GetProcessIdOfThread(thread.0) } != id {
        return Err(io::Error::other("probe thread owner changed"));
    }
    // SAFETY: the caller created the child suspended and attached it
    // to the kill-on-close job. Never retry an unexpected suspend count.
    match unsafe { ResumeThread(thread.0) } {
        1 => Ok(()),
        u32::MAX => Err(io::Error::last_os_error()),
        _ => Err(io::Error::other("unexpected probe start state")),
    }
}
