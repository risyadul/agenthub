//! Host paths and local storage permissions.

pub mod paths;
pub mod permissions;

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
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
