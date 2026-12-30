//! Darwin volume lookup. Never open another descriptor for SQLite's main
//! file: closing it could release this process's POSIX locks.
use anyhow::{Result, ensure};
use std::{
    ffi::{CStr, CString, OsStr},
    fs::OpenOptions,
    io,
    mem::MaybeUninit,
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::Path,
};

fn field<const N: usize>(bytes: &[libc::c_char; N]) -> Result<CString> {
    Ok(CStr::from_bytes_until_nul(&bytes.map(|c| c as u8))?.to_owned())
}

// Darwin returns a 32-bit length, the requested attribute_set_t (five
// bitmaps), then the 16-byte uuid_t. Every field has at most 4-byte alignment.
#[repr(C)]
#[derive(Default)]
struct Reply {
    length: u32,
    returned: [u32; 5],
    uuid: [u8; 16],
}

pub(super) fn uuid(path: &Path, device: u64) -> Result<Option<[u8; 16]>> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    // field() converts the full arrays, including bytes after the first NUL.
    let mut info = MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: path is NUL-terminated and info is only read on success.
    let info = unsafe {
        if libc::statfs(path.as_ptr(), info.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error().into());
        }
        info.assume_init()
    };
    if info.f_flags & libc::MNT_LOCAL as u32 == 0
        || field(&info.f_fstypename)?.as_bytes() != b"apfs"
    {
        return Ok(None);
    }
    let mount = field(&info.f_mntonname)?;
    let root = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(OsStr::from_bytes(mount.as_bytes()))?;
    ensure!(root.metadata()?.dev() == device, "ledger mount changed");
    let mut attrs = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: libc::ATTR_CMN_RETURNED_ATTRS,
        volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    let mut reply = Reply::default();
    // SAFETY: the directory, attrlist and writable, sized output buffer
    // remain valid for the synchronous call. Darwin retains no pointers.
    let rc = unsafe {
        libc::fgetattrlist(
            root.as_raw_fd(),
            std::ptr::addr_of_mut!(attrs).cast(),
            std::ptr::addr_of_mut!(reply).cast(),
            size_of::<Reply>(),
            0,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error().into());
    }
    ensure!(
        reply.length as usize == size_of::<Reply>()
            && reply.returned[1] & libc::ATTR_VOL_UUID != 0
            && reply.uuid != [0; 16],
        "missing ledger volume UUID"
    );
    Ok(Some(reply.uuid))
}
