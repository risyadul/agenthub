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

pub(crate) use identity as file_identity;
pub(crate) fn identity(dir: &File) -> io::Result<(u64, u64)> {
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
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::AlreadyExists {
                    return Err(e.into());
                }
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
    #[cfg(target_os = "macos")]
    reject_extended_acl(dir)?;
    Ok(())
}

pub(crate) fn lock_file(dir: &File) -> Result<File, Error> {
    use rustix::fs::{openat, Mode, OFlags};
    let flags = OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = File::from(
        match openat(
            dir,
            "process.lock",
            flags | OFlags::CREATE | OFlags::EXCL,
            Mode::from_raw_mode(0o600),
        ) {
            Ok(fd) => fd,
            // Concurrent cold creation can also report ENOENT on macOS.
            Err(rustix::io::Errno::EXIST | rustix::io::Errno::NOENT) => {
                openat(dir, "process.lock", flags, Mode::empty()).map_err(io::Error::from)?
            }
            Err(e) => return Err(io::Error::from(e).into()),
        },
    );
    verify_private(&file)?;
    Ok(file)
}

fn owned(file: &File) -> Result<(), Error> {
    let meta = file.metadata()?;
    // SAFETY: geteuid has no preconditions.
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.nlink() != 1 {
        return Err(Error::InsecurePermissions);
    }
    Ok(())
}

pub(crate) fn verify_private(file: &File) -> Result<(), Error> {
    owned(file)?;
    if file.metadata()?.mode() & 0o7777 != 0o600 {
        return Err(Error::InsecurePermissions);
    }
    #[cfg(target_os = "macos")]
    reject_extended_acl(file)?;
    Ok(())
}

// macOS ACL entries can grant access independently of mode bits. Refuse
// extended ACLs on private objects rather than guessing at effective access.
#[cfg(target_os = "macos")]
fn reject_extended_acl(file: &File) -> Result<(), Error> {
    unsafe extern "C" {
        fn acl_get_fd_np(fd: libc::c_int, kind: libc::c_int) -> *mut libc::c_void;
        fn acl_free(acl: *mut libc::c_void) -> libc::c_int;
    }
    const ACL_TYPE_EXTENDED: libc::c_int = 0x100;
    // SAFETY: borrow a live fd; release the returned ACL exactly once.
    unsafe {
        let acl = acl_get_fd_np(file.as_raw_fd(), ACL_TYPE_EXTENDED);
        if !acl.is_null() {
            acl_free(acl);
            return Err(Error::InsecurePermissions);
        }
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ENOENT) {
        Ok(())
    } else {
        Err(error.into())
    }
}

pub(crate) fn restrict(file: &File) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    owned(file)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    verify_private(file)
}

pub(crate) fn open_target(path: &Path, _restricted: bool) -> Result<File, Error> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(Error::InvalidDestination);
    }
    Ok(file)
}

pub(crate) fn new_temp(path: &Path) -> Result<File, Error> {
    use std::os::unix::fs::OpenOptionsExt;
    Ok(File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?)
}

pub(crate) fn preserve(source: &File, temp: &File) -> Result<(), Error> {
    use xattr::FileExt;
    // A Linux default directory ACL may create named grants that are
    // initially masked by 0600 but would take effect after restoring mode.
    #[cfg(target_os = "linux")]
    if temp.get_xattr("system.posix_acl_access")?.is_some() {
        temp.remove_xattr("system.posix_acl_access")?;
    }
    for key in source.list_xattr()? {
        let value = source.get_xattr(&key)?.ok_or(Error::ConcurrentWrite)?;
        temp.set_xattr(key, &value)?;
    }
    #[cfg(target_os = "macos")]
    // SAFETY: both descriptors are live; copy only the ACL, never file bytes.
    if unsafe {
        libc::fcopyfile(
            source.as_raw_fd(),
            temp.as_raw_fd(),
            std::ptr::null_mut(),
            libc::COPYFILE_ACL,
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let meta = source.metadata()?;
    temp.set_permissions(meta.permissions())?;
    if temp.metadata()?.mode() & 0o7777 != meta.mode() & 0o7777 {
        return Err(Error::InsecurePermissions);
    }
    Ok(())
}

pub(crate) fn dead(pid: u32) -> bool {
    // SAFETY: signal zero tests existence only. EPERM means possibly alive.
    pid > 0
        && pid <= i32::MAX as u32
        && unsafe { libc::kill(pid as i32, 0) } == -1
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}
