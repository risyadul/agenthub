//! Host paths and local storage permissions.

pub mod config;
pub mod fs;
pub mod paths;
pub mod permissions;
pub mod redact;

pub use paths::{HostEnv, HostPaths};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot determine an absolute {0} directory")]
    MissingDirectory(&'static str),
    #[error("--data-dir must be an absolute directory path")]
    InvalidDataDir,
    #[error("runtime data would overlap the configuration directory")]
    UnsafeDataDirOverlap,
    #[error("destination must stay inside the data directory")]
    InvalidDestination,
    #[error("resolved storage path changed during the operation")]
    PathChanged,
    #[error("local storage permissions are not private to the current user")]
    InsecurePermissions,
    #[error("another process holds the lock")]
    LockBusy,
    #[error("file kept changing during update")]
    ConcurrentWrite,
    #[error("replacement content did not survive verification")]
    VerificationFailed,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[cfg(test)]
fn private_tempdir() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    temp
}
