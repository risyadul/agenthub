use crate::Error;
use std::{
    ffi::{CString, OsStr},
    fs::File,
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::Path,
};

#[cfg(target_os = "linux")]
const ACCESS: i32 = libc::O_PATH;
#[cfg(not(target_os = "linux"))]
const ACCESS: i32 = libc::O_RDONLY;
const FLAGS: i32 = libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

pub(super) fn open(path: &Path) -> io::Result<File> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: path is NUL-terminated. Success transfers one owned fd.
    unsafe {
        let fd = libc::open(path.as_ptr(), ACCESS | FLAGS);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(File::from_raw_fd(fd))
    }
}

pub(super) fn identity(dir: &File) -> io::Result<(u64, u64)> {
    let meta = dir.metadata()?;
    Ok((meta.dev(), meta.ino()))
}

#[cfg(target_os = "macos")]
pub(super) fn case_sensitive(dir: &File) -> bool {
    // SAFETY: dir is live for the duration of the query.
    unsafe { libc::fpathconf(dir.as_raw_fd(), libc::_PC_CASE_SENSITIVE) > 0 }
}

#[cfg(target_os = "linux")]
pub(super) fn case_sensitive(dir: &File) -> bool {
    const FS_CASEFOLD_FL: libc::c_long = 0x4000_0000;
    let mut flags: libc::c_long = 0;
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: both calls use a live fd and writable, aligned output storage.
    unsafe {
        if libc::fstatfs(dir.as_raw_fd(), info.as_mut_ptr()) != 0 {
            return false;
        }
        let magic = info.assume_init().f_type;
        #[cfg(target_env = "musl")]
        let magic = magic as libc::c_long;
        match magic {
            libc::EXT4_SUPER_MAGIC | libc::F2FS_SUPER_MAGIC => {
                // O_PATH permits fstat and traversal but not ioctl. Reopen
                // the pinned directory itself, never its original pathname.
                let fd = libc::openat(dir.as_raw_fd(), c".".as_ptr(), libc::O_RDONLY | FLAGS);
                if fd < 0 {
                    return false;
                }
                let readable = File::from_raw_fd(fd);
                libc::ioctl(readable.as_raw_fd(), libc::FS_IOC_GETFLAGS, &mut flags) == 0
                    && flags & FS_CASEFOLD_FL == 0
            }
            libc::TMPFS_MAGIC | libc::BTRFS_SUPER_MAGIC => true,
            _ => false,
        }
    }
}

// A replaceable config entry could redirect the source between the final
// check and mkdirat. Check both the lexical and resolved chains. A sticky
// parent protects an existing trusted entry but not an absent name.
pub(super) fn guard_config(source: &Path, resolved: &Path) -> Result<Vec<File>, Error> {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    for path in [source, resolved] {
        for entry in path.ancestors() {
            let Some(parent) = entry.parent() else {
                continue;
            };
            let meta = match std::fs::metadata(parent) {
                Ok(meta) => meta,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            if meta.uid() != uid && meta.uid() != 0 {
                return Err(Error::InsecurePermissions);
            }
            if meta.mode() & 0o022 != 0 {
                if meta.mode() & 0o1000 == 0 {
                    return Err(Error::InsecurePermissions);
                }
                let child = std::fs::symlink_metadata(entry)?;
                if child.uid() != uid && child.uid() != 0 {
                    return Err(Error::InsecurePermissions);
                }
            }
        }
        if source == resolved {
            break;
        }
    }
    Ok(Vec::new())
}

pub(super) fn child(
    parent: &File,
    name: &OsStr,
    before_create: impl FnOnce() -> Result<Vec<File>, Error>,
) -> Result<File, Error> {
    let name = CString::new(name.as_bytes()).map_err(io::Error::from)?;
    let fd = parent.as_raw_fd();
    // SAFETY: name is one NUL-terminated normal component. Each syscall
    // uses the same live parent, and a successful open transfers one fd.
    unsafe {
        let mut child = libc::openat(fd, name.as_ptr(), ACCESS | FLAGS);
        if child < 0 && io::Error::last_os_error().kind() == io::ErrorKind::NotFound {
            let _pins = before_create()?;
            if libc::mkdirat(fd, name.as_ptr(), 0o700) != 0 {
                return Err(io::Error::last_os_error().into());
            }
            child = libc::openat(fd, name.as_ptr(), ACCESS | FLAGS);
        }
        if child < 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(File::from_raw_fd(child))
    }
}

pub(super) fn verify_directory(dir: &File) -> Result<(), Error> {
    let meta = dir.metadata()?;
    // SAFETY: geteuid has no preconditions.
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o7777 != 0o700 {
        return Err(Error::InsecurePermissions);
    }
    Ok(())
}
