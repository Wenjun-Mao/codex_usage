//! Resolve the process account independently of environment variables and
//! compare the owner SID on the same no-follow handles as the file IDs.
use anyhow::{Context, Result, ensure};
use std::{
    ffi::{OsString, c_void},
    fs::File,
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr,
};

use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::{
            ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
            SE_FILE_OBJECT,
        },
        CheckTokenMembership, DACL_SECURITY_INFORMATION, EqualSid, GetTokenInformation,
        IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSID, TOKEN_QUERY, TokenOwner, TokenUser,
        WinBuiltinAdministratorsSid, WinLocalSystemSid,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
    UI::Shell::GetUserProfileDirectoryW,
};

fn token() -> Result<OwnedHandle> {
    let mut handle = ptr::null_mut();
    // SAFETY: the process pseudo-handle is borrowed; success returns a new token.
    unsafe {
        ensure!(
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle) != 0,
            "unknown caller"
        );
        Ok(OwnedHandle::from_raw_handle(handle))
    }
}

pub(super) fn account_home() -> Result<PathBuf> {
    let token = token()?;
    let mut wide = vec![0u16; 32768];
    let mut size = wide.len() as u32;
    // SAFETY: size counts writable UTF-16 code units, including the terminator.
    ensure!(
        unsafe { GetUserProfileDirectoryW(token.as_raw_handle(), wide.as_mut_ptr(), &mut size) }
            != 0,
        "unknown user profile"
    );
    let length = wide
        .iter()
        .position(|c| *c == 0)
        .context("invalid user profile")?;
    Ok(OsString::from_wide(&wide[..length]).into())
}

struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: allocated by GetSecurityInfo or the descriptor formatter.
        unsafe { LocalFree(self.0) };
    }
}

fn matches_owner(sid: PSID, profile_root: bool) -> Result<bool> {
    let token = token()?;
    let mut used = 0;
    // TOKEN_USER and TOKEN_OWNER both begin with a SID pointer. The
    // aligned buffer holds either header plus a maximum sized SID.
    let mut buf = [ptr::null_mut::<c_void>(); 32];
    for class in [TokenUser, TokenOwner] {
        // SAFETY: sid is in the caller's live descriptor. The token buffer
        // remains in scope and is inspected before it can be reused.
        unsafe {
            ensure!(
                GetTokenInformation(
                    token.as_raw_handle(),
                    class,
                    buf.as_mut_ptr().cast(),
                    std::mem::size_of_val(&buf) as u32,
                    &mut used
                ) != 0
                    && !buf[0].is_null(),
                "missing token SID"
            );
            if EqualSid(buf[0], sid) != 0 {
                if class == TokenUser {
                    return Ok(true);
                }
                // Elevated scheduled tasks may create files with Administrators
                // as token owner. Require the same enabled owner in this token.
                let mut member = 0;
                if IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
                    && CheckTokenMembership(ptr::null_mut(), sid, &mut member) != 0
                    && member != 0
                {
                    return Ok(true);
                }
            }
        }
    }
    // Only the OS-resolved user profile itself can belong to LocalSystem.
    // SAFETY: the borrowed descriptor still owns the SID.
    Ok(profile_root && unsafe { IsWellKnownSid(sid, WinLocalSystemSid) } != 0)
}

fn owned(file: &File, path: &Path, directory: bool, private: bool) -> Result<()> {
    let mut owner = ptr::null_mut();
    let mut descriptor = ptr::null_mut();
    // SAFETY: handle and output buffers are valid. The returned descriptor
    // owns the SID; its guard outlives all SID and DACL comparisons.
    let rc = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    ensure!(
        rc == 0 && !descriptor.is_null(),
        "missing security descriptor"
    );
    let descriptor = Local(descriptor);
    let profile = !private && directory && path == account_home()?;
    ensure!(
        !owner.is_null() && matches_owner(owner, profile)?,
        "foreign ledger owner"
    );
    if private {
        let mut text = ptr::null_mut();
        let mut length = 0;
        // SAFETY: a successful call returns a LocalAlloc UTF-16 string. Length
        // includes its final zero; trim it only after checking the result.
        let ok = unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor.0,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &mut text,
                &mut length,
            )
        };
        ensure!(ok != 0 && !text.is_null(), "invalid DACL");
        let _guard = Local(text.cast());
        ensure!(length > 0 && length <= 256, "unexpected DACL size");
        // SAFETY: the allocated string is retained by _guard above.
        let wide = unsafe { std::slice::from_raw_parts(text, length as usize) };
        let acl = String::from_utf16(wide.strip_suffix(&[0]).unwrap_or(wide))?;
        let sidecar = path
            .file_name()
            .is_some_and(|n| n == "usage-ledger.sqlite3-wal" || n == "usage-ledger.sqlite3-shm");
        ensure!(
            super::acl::private_dacl(&acl, directory, sidecar),
            "unexpected ledger DACL"
        );
    }
    Ok(())
}

pub(super) fn inspect(path: &Path, dir: bool, private: bool) -> Result<(u64, u64)> {
    const READ_CONTROL: u32 = 0x20000;
    const READ_ATTRIBUTES: u32 = 0x80;
    const OPEN_REPARSE_POINT: u32 = 0x00200000;
    const BACKUP_SEMANTICS: u32 = 0x02000000;
    let file = File::options()
        .access_mode(READ_CONTROL | READ_ATTRIBUTES)
        .custom_flags(OPEN_REPARSE_POINT | BACKUP_SEMANTICS)
        .open(path)?;
    if dir {
        let info = file.metadata()?;
        ensure!(
            info.is_dir() && info.file_attributes() & 0x400 == 0,
            "reparse point"
        );
    } else {
        usage_profile::windows::single(&file)?;
    }
    owned(&file, path, dir, private)?;
    Ok(usage_profile::windows::file_id(&file)?)
}
