//! Host paths and local storage permissions.

pub mod adopt;
pub mod config;
pub mod doctor;
pub mod eject;
pub mod fs;
pub mod paths;
pub mod permissions;
pub mod planner;
pub mod plugins;
pub mod redact;
pub mod skills;
pub mod state;
#[cfg(windows)]
pub mod win_job;

pub use paths::{HostEnv, HostPaths};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid skill name, source, policy or unsafe skill path")]
    InvalidSkill,
    #[error("unmanaged skill collision or managed skill drift. Refusing to overwrite or delete")]
    SkillConflict,
    #[error(transparent)]
    Config(#[from] config::ConfigError),
    #[error("UnsupportedTargetShape: expected a supported harness configuration")]
    UnsupportedTargetShape,
    #[error("ambiguous active plugin version. Select one installation in the harness")]
    AmbiguousPluginVersion,
    #[error("invalid or unsupported server configuration")]
    InvalidServer,
    #[error("unsupported native environment binding. Use matching variable names for STDIO inheritance and explicitly select --antigravity-inherit-env on Antigravity")]
    UnsupportedBinding,
    #[error("no matching synced server")]
    NotSynced,
    #[error("cannot sync or roll back this entry safely. Use secret references or resolve the collision with rename or exclude")]
    UnsafeJournal,
    #[error("invalid ownership ledger or rollback journal")]
    InvalidState,
    #[error("transaction journal exceeds the 8 MiB limit")]
    JournalTooLarge,
    #[error("cannot verify legacy ownership. Reconcile the harness file with its saved entries before syncing")]
    UnverifiedOwnership,
    #[error("no matching active rollback transaction")]
    UnknownTransaction,
    #[error("transaction conflicts with later changes. Roll back newer changes first")]
    StaleTransaction,
    #[error("cannot detect a supported harness version")]
    UnsupportedVersion,
    #[error("invalid collision choice or duplicate server alias")]
    InvalidCollision,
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
    #[error("InsecureSecretStorePermissions: private data directory and secret file required")]
    InsecureSecretStorePermissions,
    #[error("invalid secret store or secret value")]
    InvalidSecretStore,
    #[error("secret is missing or empty")]
    MissingSecret,
    #[error("another process holds the lock")]
    LockBusy,
    #[error("file kept changing during update")]
    ConcurrentWrite,
    #[error("install outcome is uncertain. Run status to check recovery")]
    InstallUncertain(#[source] Box<Error>),
    #[error("transaction {0} requires recovery. Inspect the target and journal, then use rollback --tx {0} --recover applied or --recover aborted to confirm the install outcome")]
    RecoveryRequired(String),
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
