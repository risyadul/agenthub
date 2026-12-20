//! Create private storage at its final permissions. Refuse existing objects
//! with unexpected permissions instead of changing arbitrary user paths.

use crate::Error;
pub mod ui;
use std::{fs, path::Path};

#[cfg(unix)]
pub(crate) mod unix;
#[cfg(unix)]
pub(crate) use unix as platform;
#[cfg(windows)]
pub(crate) mod windows;
#[cfg(windows)]
pub(crate) use windows as platform;

#[cfg(test)]
thread_local! {
    pub(crate) static CASE_OVERRIDE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn check_private_directory(file: &fs::File) -> Result<(), Error> {
    platform::verify_directory(file)
}

// Keep the nearest existing config ancestor open so its identity cannot be
// recycled. Missing names inherit that directory's lookup rules.
struct Boundary<'a> {
    anchor: fs::File,
    anchor_path: &'a Path,
    suffix: &'a Path,
}

impl<'a> Boundary<'a> {
    fn new(config: &'a Path) -> Result<Self, Error> {
        for ancestor in config.ancestors() {
            if ancestor.try_exists()? {
                return Ok(Self {
                    anchor: platform::open(ancestor)?,
                    anchor_path: ancestor,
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

/// Hold the initial config identity across validation and the entire data walk.
/// A canonical path alone loses the link that selected that directory.
pub(crate) struct ConfigBinding<'a> {
    source: &'a Path,
    config: &'a Path,
    initial: Boundary<'a>,
}

impl<'a> ConfigBinding<'a> {
    pub(crate) fn pin(source: &'a Path, config: &'a Path) -> Result<Self, Error> {
        Ok(Self {
            source,
            config,
            initial: Boundary::new(config)?,
        })
    }

    fn before_create(
        &self,
        parent: &fs::File,
        remaining: &Path,
        destination: &Path,
    ) -> Result<Vec<fs::File>, Error> {
        let live = crate::paths::resolved(self.source, None)?;
        if live != self.config {
            return Err(
                if Boundary::new(&live)?.conflicts(parent, remaining)?
                    || overlaps(&live, destination)?
                {
                    Error::UnsafeDataDirOverlap
                } else {
                    Error::PathChanged
                },
            );
        }

        let pins = platform::guard_config(self.source, &live)?;
        // Newly created shared ancestors can shorten the missing suffix.
        // The original anchor itself must still name the pinned directory.
        let current = platform::open(self.initial.anchor_path)?;
        if platform::identity(&current)? != platform::identity(&self.initial.anchor)? {
            return Err(Error::PathChanged);
        }
        let boundary = Boundary::new(&live)?;
        if boundary.conflicts(parent, remaining)? {
            return Err(Error::UnsafeDataDirOverlap);
        }
        if crate::paths::resolved(self.source, None)? != live {
            return Err(Error::PathChanged);
        }
        Ok(pins)
    }
}

/// Only create missing components of a resolved harness path. Existing
/// vendor directories may be readable by others and must retain their modes.
/// Use the same pinned parent checks as CAS and the private child creation
/// primitives used by the data store (mkdirat or a restricted Windows DACL).
pub(crate) fn prepare_harness_parent(
    destination: &Path,
    binding: &ConfigBinding<'_>,
    resolve: impl Fn() -> Result<std::path::PathBuf, Error>,
) -> Result<(), Error> {
    let recheck = || {
        if resolve()? != destination {
            return Err(Error::PathChanged);
        }
        Ok(())
    };
    let mut missing = Vec::new();
    let mut dir = destination.parent().ok_or(Error::InvalidDestination)?;
    while !dir.try_exists()? {
        missing.push(dir);
        dir = dir.parent().ok_or(Error::InvalidDestination)?;
    }
    for path in missing.into_iter().rev() {
        let parent = platform::Parent::pin(dir)?;
        let name = path.file_name().ok_or(Error::InvalidDestination)?;
        let child = platform::child(parent.dir(), name, || {
            recheck()?;
            parent.verify(dir)?;
            let remaining = destination
                .strip_prefix(dir)
                .map_err(|_| Error::PathChanged)?;
            binding.before_create(parent.dir(), remaining, destination)
        })?;
        platform::verify_directory(&child)?;
        parent.verify(dir)?;
        dir = path;
    }
    recheck()
}

pub(crate) fn create_private_dir(path: &Path, binding: &ConfigBinding<'_>) -> Result<(), Error> {
    private_dir(path, binding, true).map(drop)
}

pub(crate) fn lock_file(path: &Path, binding: &ConfigBinding<'_>) -> Result<fs::File, Error> {
    let parent = path.parent().ok_or(Error::InvalidDestination)?;
    let dir = private_dir(parent, binding, true)?;
    let name = Path::new("process.lock");
    let _pins = binding.before_create(&dir, name, path)?;
    platform::lock_file(&dir)
}

pub(crate) fn private_dir(
    path: &Path,
    binding: &ConfigBinding<'_>,
    create: bool,
) -> Result<fs::File, Error> {
    let root = path.ancestors().last().ok_or(Error::InvalidDataDir)?;
    let mut dir = platform::open(root)?;
    let mut parts = path
        .strip_prefix(root)
        .map_err(|_| Error::InvalidDataDir)?
        .components();
    loop {
        let remaining = parts.as_path();
        if binding.initial.conflicts(&dir, remaining)? {
            return Err(Error::UnsafeDataDirOverlap);
        }
        match parts.next() {
            Some(std::path::Component::Normal(name)) => {
                dir = platform::child(&dir, name, || {
                    if !create {
                        return Err(Error::PathChanged);
                    }
                    binding.before_create(&dir, remaining, path)
                })?
            }
            Some(_) => return Err(Error::InvalidDataDir),
            None => break,
        }
    }
    platform::verify_directory(&dir)?;
    Ok(dir)
}

/// Check a regular file without accepting a symlink in its place.
pub fn assert_private_file(path: &Path) -> Result<(), Error> {
    check_file(path)
}

#[cfg(feature = "cas-test-hooks")]
pub fn assert_private_handle(file: &fs::File) -> Result<(), Error> {
    platform::verify_private(file)
}

#[cfg(all(feature = "cas-test-hooks", windows))]
pub fn inherited_fixture(path: &Path) -> Result<(), Error> {
    platform::create_inherited_fixture(path)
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

    fn create(path: &Path, config: &Path) -> Result<(), Error> {
        create_private_dir(path, &ConfigBinding::pin(config, config)?)
    }

    #[test]
    fn private_directory_can_be_reopened_but_a_file_cannot() {
        let temp = crate::private_tempdir();
        let paths = HostPaths::resolve(&HostEnv::isolated(temp.path())).unwrap();
        paths.create_data_dir().unwrap();
        paths.create_data_dir().unwrap();
        let file = paths.destination(Path::new("process.lock")).unwrap();
        fs::write(&file, "").unwrap();
        assert!(create(&file, paths.config_dir()).is_err());
        assert!(assert_private_file(paths.data_dir()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn requires_owner_only_modes() {
        use std::os::unix::fs::PermissionsExt;
        let temp = crate::private_tempdir();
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
        let temp = crate::private_tempdir();
        let paths = HostPaths::resolve(&HostEnv::isolated(temp.path())).unwrap();
        paths.create_data_dir().unwrap();
        windows::verify_directory(&windows::open(paths.data_dir()).unwrap()).unwrap();
        let child = paths.data_dir().join("inherited");
        fs::create_dir(&child).unwrap();
        assert!(matches!(
            create(&child, paths.config_dir()),
            Err(Error::InsecurePermissions)
        ));
        assert!(windows::verify_file(&child.join("absent")).is_err());
    }
}
