use crate::Error;
use std::{
    ffi::{CString, OsStr},
    fs::{File, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::Path,
};

const FLAGS: i32 = libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

pub(super) fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).custom_flags(FLAGS).open(path)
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
                libc::ioctl(dir.as_raw_fd(), libc::FS_IOC_GETFLAGS, &mut flags) == 0
                    && flags & FS_CASEFOLD_FL == 0
            }
            libc::TMPFS_MAGIC | libc::BTRFS_SUPER_MAGIC => true,
            _ => false,
        }
    }
}

pub(super) fn child(parent: &File, name: &OsStr) -> io::Result<File> {
    let name = CString::new(name.as_bytes())?;
    let fd = parent.as_raw_fd();
    // SAFETY: name is one NUL-terminated normal component. Each syscall
    // uses the same live parent, and a successful open transfers one fd.
    unsafe {
        let mut child = libc::openat(fd, name.as_ptr(), libc::O_RDONLY | FLAGS);
        if child < 0 && io::Error::last_os_error().kind() == io::ErrorKind::NotFound {
            if libc::mkdirat(fd, name.as_ptr(), 0o700) != 0 {
                return Err(io::Error::last_os_error());
            }
            child = libc::openat(fd, name.as_ptr(), libc::O_RDONLY | FLAGS);
        }
        if child < 0 {
            return Err(io::Error::last_os_error());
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
