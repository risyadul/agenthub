//! Optimistic read/patch/replace for files shared with other applications.
//! The last hash check and rename are separate syscalls. Cooperating Hub
//! writers must also hold ProcessLock. Verification reports a lost write
//! without replaying an edit that may already have taken effect.
use crate::{permissions::platform, Error, HostPaths};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const PREFIX: &str = ".agenthub-tmp-";
const RETRIES: usize = 3;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PermissionMode {
    #[default]
    PreserveExisting,
    EnforceRestricted,
}

#[derive(Default)]
pub struct CasFileWriter {
    mode: PermissionMode,
}

impl CasFileWriter {
    pub fn new(mode: PermissionMode) -> Self {
        Self { mode }
    }

    /// Patch a harness file. None represents absence, distinct from an empty
    /// file. The callback must be replayable against a newer snapshot.
    pub fn update(
        &self,
        path: &Path,
        patch: impl FnMut(Option<&[u8]>) -> Result<Vec<u8>, Error>,
    ) -> Result<(), Error> {
        let absolute = if path.is_absolute() {
            path.to_owned()
        } else {
            std::env::current_dir()?.join(path)
        };
        self.apply(
            || crate::paths::resolved(&absolute, None),
            |_| Ok(()),
            patch,
            || {},
        )
    }

    /// Runtime files always use restricted permissions and the HostPaths
    /// boundary check for the destination and its temporary sibling.
    pub fn update_data(
        paths: &HostPaths,
        relative: &Path,
        patch: impl FnMut(Option<&[u8]>) -> Result<Vec<u8>, Error>,
    ) -> Result<(), Error> {
        paths.create_data_dir()?;
        Self::new(PermissionMode::EnforceRestricted).apply(
            || paths.destination(relative),
            |temp| {
                let name = temp
                    .strip_prefix(paths.data_dir())
                    .map_err(|_| Error::InvalidDestination)?;
                if paths.destination(name)? != temp {
                    return Err(Error::PathChanged);
                }
                Ok(())
            },
            patch,
            || {},
        )
    }

    fn apply(
        &self,
        resolve: impl Fn() -> Result<PathBuf, Error>,
        check_temp: impl Fn(&Path) -> Result<(), Error>,
        mut patch: impl FnMut(Option<&[u8]>) -> Result<Vec<u8>, Error>,
        after_replace: impl FnOnce(),
    ) -> Result<(), Error> {
        let path = resolve()?;
        let parent = path.parent().ok_or(Error::InvalidDestination)?;
        let restricted = self.mode == PermissionMode::EnforceRestricted;
        for _ in 0..=RETRIES {
            if resolve()? != path {
                return Err(Error::PathChanged);
            }
            let original = open(&path, restricted)?;
            if let Some(file) = &original {
                if restricted {
                    platform::restrict(file)?;
                }
            }
            let bytes = original.as_ref().map(read).transpose()?;
            let expected = bytes.as_deref().map(Sha256::digest);
            let output = patch(bytes.as_deref())?;
            if resolve()? != path {
                return Err(Error::PathChanged);
            }
            if restricted {
                // The patch may have taken a long time. Recheck the actual
                // destination before allowing plaintext into a temporary file.
                let current = open(&path, false)?;
                if !same_snapshot(&original, &current)? {
                    continue;
                }
                if let Some(file) = current {
                    platform::verify_private(&file)?;
                }
            }
            let random =
                getrandom::u64().map_err(|_| io::Error::other("cannot generate temporary name"))?;
            let temp_path = parent.join(format!("{PREFIX}{}-{random:016x}", std::process::id()));
            check_temp(&temp_path)?;
            // Declare cleanup first so Windows closes the handle before unlink.
            let mut temp = Temp(None);
            let mut file = platform::new_temp(&temp_path)?;
            temp.0 = Some(temp_path.clone());
            platform::verify_private(&file)?;
            file.write_all(&output)?;
            #[cfg(unix)]
            if let Some(source) = &original {
                if !restricted {
                    platform::preserve(source, &file)?
                }
            }
            file.sync_all()?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let meta = fs::symlink_metadata(&temp_path)?;
                if (meta.dev(), meta.ino()) != platform::identity(&file)? {
                    return Err(Error::PathChanged);
                }
            }

            check_temp(&temp_path)?;
            if resolve()? != path {
                return Err(Error::PathChanged);
            }
            let current = open(&path, false)?;
            if !same_snapshot(&original, &current)? {
                continue;
            }
            if let Some(file) = &current {
                if restricted {
                    platform::verify_private(file)?
                }
            }
            if current
                .as_ref()
                .map(read)
                .transpose()?
                .as_deref()
                .map(Sha256::digest)
                != expected
            {
                continue;
            }
            drop(current);
            drop(file);
            #[cfg(windows)]
            if original.is_some() && !restricted {
                platform::replace_existing(&path, &temp_path)?;
            } else {
                // Do not merge any old ACL back onto a restricted replacement.
                fs::rename(&temp_path, &path)?;
            }
            #[cfg(unix)]
            fs::rename(&temp_path, &path)?;
            temp.0 = None;
            after_replace();
            if resolve()? != path {
                return Err(Error::PathChanged);
            }
            let installed = open(&path, false)?.ok_or(Error::VerificationFailed)?;
            if restricted || original.is_none() {
                platform::verify_private(&installed)?
            }
            return if read(&installed)? == output {
                Ok(())
            } else {
                Err(Error::VerificationFailed)
            };
        }
        Err(Error::ConcurrentWrite)
    }
}

// A replacement inode can have the same contents but different permissions.
fn same_snapshot(original: &Option<File>, current: &Option<File>) -> Result<bool, Error> {
    match (original, current) {
        (Some(a), Some(b)) => Ok(platform::file_identity(a)? == platform::file_identity(b)?),
        (None, None) => Ok(true),
        _ => Ok(false),
    }
}

fn open(path: &Path, restricted: bool) -> Result<Option<File>, Error> {
    match platform::open_target(path, restricted) {
        Ok(file) => Ok(Some(file)),
        Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn read(mut file: &File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

struct Temp(Option<PathBuf>);
impl Drop for Temp {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

/// Called explicitly by sync/doctor. Unknown PID status counts as live.
pub fn sweep_stale(directory: &Path) -> io::Result<usize> {
    if !fs::symlink_metadata(directory)?.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut removed = 0;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some((pid, random)) = name
            .to_str()
            .and_then(|s| s.strip_prefix(PREFIX))
            .and_then(|s| s.split_once('-'))
        else {
            continue;
        };
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        if pid == 0 || random.is_empty() || !random.bytes().all(|b| b.is_ascii_alphanumeric()) {
            continue;
        }
        let meta = match fs::symlink_metadata(entry.path()) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            other => other?,
        };
        if !meta.is_file() {
            continue;
        }
        let old = meta
            .modified()?
            .elapsed()
            .is_ok_and(|age| age > Duration::from_secs(3600));
        if old || platform::dead(pid) {
            match fs::remove_file(entry.path()) {
                Ok(()) => removed += 1,
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
#[path = "cas_tests.rs"]
mod tests;
