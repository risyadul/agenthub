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
    /// Reuse the transaction lock for nested secret and snapshot updates.
    pub fn verify(&self, paths: &HostPaths) -> Result<(), Error> {
        paths.verify_data_dir()?;
        let parent = platform::Parent::pin(paths.data_dir())?;
        if !parent.matches(LOCK_NAME.as_ref(), self.id)? {
            return Err(Error::PathChanged);
        }
        Ok(())
    }

    /// Read through the verified handle, never by reopening a checked path.
    pub fn read_private(&self, paths: &HostPaths, name: &str) -> Result<Option<Vec<u8>>, Error> {
        use std::io::Read;
        self.with_private_file(paths, name, |file| {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            Ok(bytes)
        })
    }

    /// Check a prospective private destination without reading its contents.
    /// A missing leaf can be created with restricted permissions on commit.
    pub(crate) fn check_private_destination(
        &self,
        paths: &HostPaths,
        name: &str,
    ) -> Result<(), Error> {
        self.with_private_file(paths, name, |_| Ok(())).map(drop)
    }

    fn with_private_file<T>(
        &self,
        paths: &HostPaths,
        name: &str,
        inspect: impl FnOnce(&mut File) -> Result<T, Error>,
    ) -> Result<Option<T>, Error> {
        use std::path::Path;
        let path = paths.runtime_destination(Path::new(name))?;
        self.verify(paths)?;
        let directory = path.parent().ok_or(Error::InvalidDestination)?;
        let parent = platform::Parent::pin(directory)?;
        let leaf = path.file_name().ok_or(Error::InvalidDestination)?;
        let mut file = match parent.target(leaf, false) {
            Ok(file) => file,
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        platform::verify_private(&file)?;
        #[cfg(windows)]
        platform::check_single_stream(&file)?;
        let result = inspect(&mut file)?;
        platform::verify_private(&file)?;
        parent.verify(directory)?;
        if paths.runtime_destination(Path::new(name))? != path
            || !parent.matches(leaf, platform::file_identity(&file)?)?
        {
            return Err(Error::PathChanged);
        }
        Ok(Some(result))
    }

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
        Self::try_file(paths.open_lock()?)
    }

    /// A preview may observe a fresh installation. Never create a directory,
    /// change permissions or create the transaction lock just to read it.
    pub fn try_existing(paths: &HostPaths) -> Result<Option<Self>, Error> {
        let path = paths.destination(std::path::Path::new(LOCK_NAME))?;
        if path != paths.data_dir().join(LOCK_NAME) {
            return Err(Error::PathChanged);
        }
        if !path.try_exists()? {
            return Ok(None);
        }
        let parent = platform::Parent::pin(paths.data_dir())?;
        let file = parent.target(LOCK_NAME.as_ref(), false)?;
        platform::verify_private(&file)?;
        let lock = Self::try_file(file)?;
        parent.verify(paths.data_dir())?;
        if !parent.matches(LOCK_NAME.as_ref(), lock.id)? {
            return Err(Error::PathChanged);
        }
        Ok(Some(lock))
    }

    fn try_file(file: File) -> Result<Self, Error> {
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
    #[cfg(unix)]
    #[test]
    fn preview_cannot_recreate_a_moved_data_root() {
        let home = crate::private_tempdir();
        let paths = HostPaths::resolve(&HostEnv::isolated(home.path())).unwrap();
        drop(ProcessLock::lock(&paths).unwrap());
        let lock = ProcessLock::try_existing(&paths).unwrap().unwrap();
        std::fs::rename(paths.data_dir(), home.path().join("moved")).unwrap();
        assert!(lock.verify(&paths).is_err());
        assert!(!paths.data_dir().exists());
    }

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
