//! Create private storage at its final permissions. Refuse existing objects
//! with unexpected permissions instead of changing arbitrary user paths.

use crate::Error;
use std::{fs, path::Path};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

#[cfg(test)]
thread_local! {
    pub(crate) static CASE_OVERRIDE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

// Keep the nearest existing config ancestor open so its identity cannot be
// recycled. Missing names inherit that directory's lookup rules.
struct Boundary<'a> {
    anchor: fs::File,
    suffix: &'a Path,
}

impl<'a> Boundary<'a> {
    fn new(config: &'a Path) -> Result<Self, Error> {
        for ancestor in config.ancestors() {
            if ancestor.try_exists()? {
                return Ok(Self {
                    anchor: platform::open(ancestor)?,
                    suffix: config
                        .strip_prefix(ancestor)
                        .map_err(|_| Error::PathChanged)?,
                });
            }
        }
        Err(Error::PathChanged)
    }

    fn conflicts(&self, directory: &fs::File, remaining: &Path) -> Result<bool, Error> {
        if platform::identity(&self.anchor)? != platform::identity(directory)? {
            return Ok(false);
        }
        if remaining.starts_with(self.suffix) {
            return Ok(true);
        }
        #[cfg(test)]
        let sensitive = CASE_OVERRIDE
            .get()
            .unwrap_or_else(|| platform::case_sensitive(directory));
        #[cfg(not(test))]
        let sensitive = platform::case_sensitive(directory);
        if sensitive {
            return Ok(false);
        }
        let mut names = remaining.iter();
        // On unknown/folding volumes only ASCII differences are conclusive.
        // Reject ambiguous Unicode aliases without lossy conversion.
        Ok(self.suffix.iter().all(|a| {
            names
                .next()
                .is_some_and(|b| !a.is_ascii() || !b.is_ascii() || a.eq_ignore_ascii_case(b))
        }))
    }
}

pub(crate) fn overlaps(config: &Path, path: &Path) -> Result<bool, Error> {
    let boundary = Boundary::new(config)?;
    for ancestor in path.ancestors() {
        if !ancestor.try_exists()? || !ancestor.is_dir() {
            continue;
        }
        let dir = platform::open(ancestor)?;
        let rest = path
            .strip_prefix(ancestor)
            .map_err(|_| Error::PathChanged)?;
        if boundary.conflicts(&dir, rest)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn create_private_dir(path: &Path, config: &Path) -> Result<(), Error> {
    let boundary = Boundary::new(config)?;
    let root = path.ancestors().last().ok_or(Error::InvalidDataDir)?;
    let mut dir = platform::open(root)?;
    let mut parts = path
        .strip_prefix(root)
        .map_err(|_| Error::InvalidDataDir)?
        .components();
    loop {
        if boundary.conflicts(&dir, parts.as_path())? {
            return Err(Error::UnsafeDataDirOverlap);
        }
        match parts.next() {
            Some(std::path::Component::Normal(name)) => dir = platform::child(&dir, name)?,
            Some(_) => return Err(Error::InvalidDataDir),
            None => break,
        }
    }
    platform::verify_directory(&dir)
}

/// Check a regular file without accepting a symlink in its place.
pub fn assert_private_file(path: &Path) -> Result<(), Error> {
    check_file(path)
}

fn check_file(path: &Path) -> Result<(), Error> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() {
        return Err(Error::InsecurePermissions);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mode = 0o600;
        // SAFETY: geteuid has no preconditions.
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o7777 != mode {
            return Err(Error::InsecurePermissions);
        }
        Ok(())
    }
    #[cfg(windows)]
    windows::verify_file(path)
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
        assert!(create_private_dir(&file, paths.config_dir()).is_err());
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
        windows::verify_directory(&windows::open(paths.data_dir()).unwrap()).unwrap();
        let child = paths.data_dir().join("inherited");
        fs::create_dir(&child).unwrap();
        assert!(matches!(
            create_private_dir(&child, paths.config_dir()),
            Err(Error::InsecurePermissions)
        ));
        assert!(windows::verify_file(&child.join("absent")).is_err());
    }
}
