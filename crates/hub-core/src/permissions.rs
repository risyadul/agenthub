//! Create private storage at its final permissions. Refuse existing objects
//! with unexpected permissions instead of changing arbitrary user paths.

use crate::Error;
use std::{fs, path::Path};

#[cfg(windows)]
mod windows;

pub(crate) fn create_private_dir(path: &Path) -> Result<(), Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)?;
    }
    #[cfg(windows)]
    windows::create(path)?;

    check(path, true)
}

/// Check a regular file without accepting a symlink in its place.
pub fn assert_private_file(path: &Path) -> Result<(), Error> {
    check(path, false)
}

fn check(path: &Path, directory: bool) -> Result<(), Error> {
    let meta = fs::symlink_metadata(path)?;
    let expected_type = if directory {
        meta.is_dir()
    } else {
        meta.is_file()
    };
    if !expected_type {
        return Err(Error::InsecurePermissions);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mode = if directory { 0o700 } else { 0o600 };
        // SAFETY: geteuid has no preconditions.
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o7777 != mode {
            return Err(Error::InsecurePermissions);
        }
        Ok(())
    }
    #[cfg(windows)]
    windows::verify(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HostEnv, HostPaths};

    #[test]
    fn private_directory_can_be_reopened_but_a_file_cannot() {
        let temp = tempfile::tempdir().unwrap();
        let paths = HostPaths::resolve(&HostEnv::isolated(temp.path())).unwrap();
        paths.create_data_dir().unwrap();
        paths.create_data_dir().unwrap();
        let file = paths.destination(Path::new("process.lock")).unwrap();
        fs::write(&file, "").unwrap();
        assert!(create_private_dir(&file).is_err());
        assert!(assert_private_file(paths.data_dir()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn requires_owner_only_modes() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let paths = HostPaths::resolve(&HostEnv::isolated(temp.path())).unwrap();
        paths.create_data_dir().unwrap();
        let dir = paths.data_dir();
        assert_eq!(
            fs::metadata(dir).unwrap().permissions().mode() & 0o7777,
            0o700
        );
        let file = dir.join("secrets.json");
        fs::write(&file, "").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        assert_private_file(&file).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(matches!(
            assert_private_file(&file),
            Err(Error::InsecurePermissions)
        ));
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            paths.create_data_dir(),
            Err(Error::InsecurePermissions)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn protected_current_user_dacl_and_inherited_dacl_refusal() {
        let temp = tempfile::tempdir().unwrap();
        let paths = HostPaths::resolve(&HostEnv::isolated(temp.path())).unwrap();
        paths.create_data_dir().unwrap();
        windows::verify(paths.data_dir()).unwrap();
        let child = paths.data_dir().join("inherited");
        fs::create_dir(&child).unwrap();
        assert!(matches!(
            create_private_dir(&child),
            Err(Error::InsecurePermissions)
        ));
        assert!(windows::verify(&child.join("absent")).is_err());
    }
}
