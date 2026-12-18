//! Windows counterpart of no-follow chmod: inspect and secure the same handle.
use anyhow::{Context, Result, ensure};
use std::{
    fs::{File, Metadata},
    io::{self, ErrorKind},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    ptr,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_FILE_OBJECT,
            SetSecurityInfo,
        },
        DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, PROTECTED_DACL_SECURITY_INFORMATION,
    },
    Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, GetFileInformationByHandle,
        READ_CONTROL, WRITE_DAC,
    },
};

pub(super) fn verify_lock(path: &Path, held: &File) -> Result<()> {
    let current = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let identity = |file: &File| -> Result<_> {
        let mut info = Default::default();
        // SAFETY: the handle is borrowed and the output lives through the call.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        ensure!(
            info.nNumberOfLinks == 1 && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "invalid maintenance lock"
        );
        Ok((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    };
    ensure!(
        identity(&current)? == identity(held)?,
        "maintenance lock changed"
    );
    Ok(())
}

fn open(path: &Path, secure: bool) -> io::Result<File> {
    File::options()
        // Updating a protected DACL on NTFS also reads the existing control.
        .access_mode(FILE_READ_ATTRIBUTES | if secure { READ_CONTROL | WRITE_DAC } else { 0 })
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn validated(file: File, directory: bool, secure: bool) -> Result<Option<File>> {
    let mut info = Default::default();
    // SAFETY: file owns the open handle; the API fills its metadata output.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    ensure!(
        info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) == directory
            && (directory || info.nNumberOfLinks <= 1),
        "refusing reparse point, hard link or changed ledger state"
    );
    if !directory && info.nNumberOfLinks == 0 {
        return Ok(None);
    }
    if secure {
        set_owner_acl(&file, directory)?;
    }
    Ok(Some(file))
}

pub(super) fn inspect_handle(path: &Path, directory: bool, secure: bool) -> Result<()> {
    validated(open(path, secure)?, directory, secure)?.context("ledger file unlinked")?;
    Ok(())
}

// SQLite may unlink the WAL or SHM as its last connection closes. Check the
// name and any replacement anew; neither a detached handle nor access denial
// proves absence. Never repeat an ACL change or tolerate a linked substitute.
pub(super) fn sidecar(path: &Path, secure: bool) -> Result<Option<Metadata>> {
    for first in [true, false] {
        let file = match open(path, secure) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) if first && e.kind() == ErrorKind::PermissionDenied => continue,
            Err(e) => return Err(e.into()),
        };
        if let Some(file) = validated(file, false, secure)? {
            return Ok(Some(file.metadata()?));
        }
    }
    anyhow::bail!("SQLite sidecar repeatedly unlinked")
}

fn set_owner_acl(file: &File, directory: bool) -> Result<()> {
    // Protected DACL, owner full access only. New SQLite sidecars inherit it.
    let acl = if directory {
        "D:P(A;OICI;FA;;;OW)\0"
    } else {
        "D:P(A;;FA;;;OW)\0"
    };
    let wide: Vec<_> = acl.encode_utf16().collect();
    let mut descriptor = ptr::null_mut();
    // SAFETY: input is NUL terminated. The returned descriptor owns the DACL.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    let mut dacl = ptr::null_mut();
    let (mut present, mut defaulted) = (0, 0);
    // SAFETY: descriptor outlives SetSecurityInfo, file owns the handle, and
    // the code rejects a null DACL (which would grant unrestricted access).
    let ok = unsafe {
        let applied =
            GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) != 0
                && present != 0
                && !dacl.is_null()
                && SetSecurityInfo(
                    file.as_raw_handle(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    dacl,
                    ptr::null_mut(),
                ) == 0;
        LocalFree(descriptor);
        applied
    };
    ensure!(ok, "cannot set private ledger ACL");
    Ok(())
}
