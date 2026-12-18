//! Apply a protected, owner-only DACL through the pinned file handle.
use anyhow::{Result, ensure};
use std::{
    fs::File,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr,
};
use windows_sys::Win32::{
    Foundation::{INVALID_HANDLE_VALUE, LocalFree},
    Security::{
        Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_FILE_OBJECT,
            SetSecurityInfo,
        },
        DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, PROTECTED_DACL_SECURITY_INFORMATION,
    },
    Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
        READ_CONTROL, ReOpenFile, WRITE_DAC,
    },
};

/// Return the same NTFS identity as Windows Python's stat and fstat.
/// The older GetFileInformationByHandle returns only the low volume word.
pub fn file_id(file: &File) -> std::io::Result<(u64, u64)> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
    };
    let mut info = FILE_ID_INFO::default();
    // SAFETY: file owns the handle, and the class, output and size agree.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let id = u128::from_le_bytes(info.FileId.Identifier);
    let inode = u64::try_from(id)
        .map_err(|_| std::io::Error::other("file id too wide for a rollout checkpoint"))?;
    Ok((info.VolumeSerialNumber, inode))
}

pub fn open_dir(path: &Path) -> Result<File> {
    Ok(File::options()
        // ReOpenFile on a directory can fail even with BACKUP_SEMANTICS.
        .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL | WRITE_DAC)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?)
}

pub(super) fn directory_id(path: &Path) -> Result<(u64, u64)> {
    use std::os::windows::fs::MetadataExt;
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let info = file.metadata()?;
    ensure!(
        info.is_dir() && info.file_attributes() & 0x400 == 0,
        "collector directory changed"
    );
    Ok(file_id(&file)?)
}

pub fn regular(path: &Path) -> Result<()> {
    let file = File::options()
        .read(true)
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    single(&file)
}

pub fn single(file: &File) -> Result<()> {
    let mut info = Default::default();
    // SAFETY: the file stays open and info is writable.
    ensure!(
        unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0
            && info.dwFileAttributes & (0x400 | 0x10) == 0
            && info.nNumberOfLinks == 1,
        "linked private state"
    );
    Ok(())
}

pub fn secure(file: &File, directory: bool) -> Result<()> {
    let mut info = Default::default();
    // SAFETY: file stays open, info is a writable BY_HANDLE_FILE_INFORMATION.
    ensure!(
        unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0
            && info.dwFileAttributes & 0x400 == 0
            && (info.dwFileAttributes & 0x10 != 0) == directory
            && (directory || info.nNumberOfLinks == 1),
        "invalid or hard-linked private state"
    );
    if directory {
        return apply_acl(file.as_raw_handle(), true);
    }
    // A tempfile handle need not include WRITE_DAC. Reopen the same object,
    // never resolve another pathname while applying the security descriptor.
    let raw = unsafe {
        ReOpenFile(
            file.as_raw_handle(),
            READ_CONTROL | WRITE_DAC,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            0,
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: ReOpenFile returned an owned handle.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    apply_acl(handle.as_raw_handle(), false)
}

fn apply_acl(handle: std::os::windows::io::RawHandle, directory: bool) -> Result<()> {
    let acl = if directory {
        "D:P(A;OICI;FA;;;OW)\0"
    } else {
        "D:P(A;;FA;;;OW)\0"
    };
    let wide: Vec<u16> = acl.encode_utf16().collect();
    let mut descriptor = ptr::null_mut();
    // SAFETY: NUL-terminated UTF-16 input, descriptor released below.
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
    let mut present = 0;
    let mut defaulted = 0;
    let mut dacl = ptr::null_mut();
    // SAFETY: dacl borrows descriptor until LocalFree; never install a null DACL.
    let success = unsafe {
        let ok = GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted)
            != 0
            && present != 0
            && !dacl.is_null()
            && SetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                dacl,
                ptr::null_mut(),
            ) == 0;
        LocalFree(descriptor);
        ok
    };
    ensure!(success, "cannot secure private state ACL");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_directory_and_tempfile_survive_repeated_protection() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = open_dir(root.path())?;
        secure(&dir, true)?;
        let temp = tempfile::NamedTempFile::new_in(root.path())?;
        secure(temp.as_file(), false)?;
        let path = root.path().join("settings.json");
        let file = temp.persist(&path)?;
        secure(&open_dir(root.path())?, true)?;
        secure(&File::open(&path)?, false)?;
        assert!(secure(&file, true).is_err());
        assert!(secure(&dir, false).is_err());
        Ok(())
    }
}
