use crate::{permissions::platform, Error, HostPaths};
use std::fs::{File, TryLockError};
use std::sync::Mutex;

pub(crate) const LOCK_NAME: &str = "process.lock";

// The canonical name is reserved even when no lock is held locally. Track
// handles as well, so another spelling (including a hard link outside the
// data root) cannot bypass that check while we hold the lock.
static HELD: Mutex<Vec<platform::FileId>> = Mutex::new(Vec::new());

pub(super) fn reject_held(file: &File) -> Result<(), Error> {
    let id = platform::file_identity(file)?;
    if HELD.lock().unwrap().contains(&id) {
        return Err(Error::InvalidDestination);
    }
    Ok(())
}

/// The handle owns the exclusive flock (Unix) or LockFileEx (Windows).
/// Closing the last handle releases it. Never unlink a contended lock.
#[derive(Debug)]
pub struct ProcessLock {
    _file: File,
    id: platform::FileId,
}

impl Drop for ProcessLock {
    fn drop(&mut self) {
        // Release the registration while this guard still owns the OS lock.
        HELD.lock().unwrap().retain(|id| *id != self.id);
    }
}

impl ProcessLock {
    fn register(file: File) -> Result<Self, Error> {
        let id = platform::file_identity(&file)?;
        HELD.lock().unwrap().push(id);
        Ok(Self { _file: file, id })
    }

    pub fn lock(paths: &HostPaths) -> Result<Self, Error> {
        let file = paths.open_lock()?;
        file.lock()?;
        Self::register(file)
    }
    pub fn try_lock(paths: &HostPaths) -> Result<Self, Error> {
        let file = paths.open_lock()?;
        file.try_lock().map_err(|e| match e {
            TryLockError::WouldBlock => Error::LockBusy,
            TryLockError::Error(e) => Error::Io(e),
        })?;
        Self::register(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{permissions::assert_private_file, HostEnv};
    #[test]
    fn contention_and_release() {
        let temp = crate::private_tempdir();
        let paths = HostPaths::resolve(&HostEnv::isolated(temp.path())).unwrap();
        let held = ProcessLock::try_lock(&paths).unwrap();
        assert_private_file(&paths.data_dir().join("process.lock")).unwrap();
        assert!(matches!(
            ProcessLock::try_lock(&paths),
            Err(Error::LockBusy)
        ));
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| ProcessLock::lock(&paths).unwrap());
            drop(held);
            drop(waiter.join().unwrap());
        });
        ProcessLock::try_lock(&paths).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn refuses_broad_modes_links_and_overlap() {
        use std::{
            fs,
            os::unix::fs::{symlink, PermissionsExt},
        };
        let temp = crate::private_tempdir();
        let paths = HostPaths::resolve(&HostEnv::isolated(temp.path())).unwrap();
        paths.create_data_dir().unwrap();
        let lock = paths.data_dir().join("process.lock");
        fs::write(&lock, "").unwrap();
        fs::set_permissions(&lock, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            ProcessLock::lock(&paths),
            Err(Error::InsecurePermissions)
        ));
        fs::remove_file(&lock).unwrap();
        fs::create_dir_all(paths.config_dir()).unwrap();
        let target = paths.config_dir().join("file");
        symlink(&target, &lock).unwrap();
        assert!(matches!(
            ProcessLock::lock(&paths),
            Err(Error::UnsafeDataDirOverlap)
        ));
        assert!(!target.exists());
    }

    #[test]
    fn r1_warn_001_concurrent_cold_start() {
        use crate::HostEnv;
        for _ in 0..4 {
            let dir = crate::private_tempdir();
            let paths = HostPaths::resolve(&HostEnv::isolated(dir.path())).unwrap();
            let start = std::sync::Barrier::new(8);
            std::thread::scope(|scope| {
                for _ in 0..8 {
                    scope.spawn(|| {
                        start.wait();
                        let _guard = ProcessLock::lock(&paths).unwrap();
                    });
                }
            });
        }
    }

    #[test]
    fn cross_process_contention() {
        const FIXTURE: &str = "AGENTHUB_LOCK_TEST_FIXTURE";
        if let Some(path) = std::env::var_os(FIXTURE) {
            let paths =
                HostPaths::resolve(&HostEnv::isolated(std::path::Path::new(&path))).unwrap();
            assert!(matches!(
                ProcessLock::try_lock(&paths),
                Err(Error::LockBusy)
            ));
            return;
        }
        let temp = crate::private_tempdir();
        let paths = HostPaths::resolve(&HostEnv::isolated(temp.path())).unwrap();
        let guard = ProcessLock::lock(&paths).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "fs::lock::tests::cross_process_contention"])
            .env(FIXTURE, temp.path())
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stdout)
        );
        drop(guard);
        ProcessLock::try_lock(&paths).unwrap();
    }
}
