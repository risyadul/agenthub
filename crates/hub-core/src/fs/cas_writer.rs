//! Optimistic read/patch/replace for files shared with other applications.
//! For an existing file the final entry check and rename are separate syscalls.
//! A non-cooperating writer can still race in that interval. Cooperating Hub
//! writers must also hold ProcessLock. Verification reports a lost write
//! without replaying an edit that may already have taken effect.
use crate::{permissions::platform, Error, HostPaths};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const PREFIX: &str = ".agenthub-tmp-";
const RETRIES: usize = 3;

#[cfg(any(test, feature = "cas-test-hooks"))]
type WriteHook = fn(&File, &File);

#[cfg(any(test, feature = "cas-test-hooks"))]
thread_local! {
    /// Inspect both pinned handles at the last boundary before writing.
    pub static BEFORE_RESTRICTED_WRITE: std::cell::Cell<Option<WriteHook>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(feature = "cas-test-hooks")]
thread_local! {
    /// One-shot hook for the public harness writer. Runtime ledger and
    /// journal writes use update_data and never consume this hook.
    pub static AFTER_HARNESS_INSTALL: std::cell::Cell<Option<fn(&Path)>> =
        const { std::cell::Cell::new(None) };
}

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

    /// Test the actual directory's replacement primitive with two empty
    /// private siblings. Preflight every selected file before writing any
    /// credentials. The real CAS reopens and revalidates both handles.
    pub fn preflight_plaintext(path: &Path) -> Result<(), Error> {
        let directory = path.parent().ok_or(Error::InvalidDestination)?;
        let name = path.file_name().ok_or(Error::InvalidDestination)?;
        if name.eq_ignore_ascii_case(super::lock::LOCK_NAME) {
            return Err(Error::InvalidDestination);
        }
        let parent = platform::Parent::pin(directory)?;
        let live = parent.target(name, true)?;
        super::lock::reject_held(&live)?;
        #[cfg(windows)]
        {
            platform::check_single_stream(&live)?;
            if live.metadata()?.permissions().readonly() {
                return Err(Error::InsecurePermissions);
            }
        }
        platform::restrict(&live)?;
        let id = platform::file_identity(&live)?;
        #[cfg(windows)]
        if !parent.can_reopen_for_delete(name, id, &platform::Access::snapshot(&live)?)? {
            return Err(Error::InsecurePermissions);
        }
        let from = temp_name()?;
        let to = temp_name()?;
        let mut source = Temp::empty(&parent, &from)?;
        let mut target = Temp::empty(&parent, &to)?;
        parent.verify(directory)?;
        if !parent.matches(&from, source.id)? || !parent.matches(&to, target.id)? {
            return Err(Error::PathChanged);
        }
        parent.install(
            &from,
            &to,
            true,
            true,
            #[cfg(windows)]
            &mut source.cleanup,
        )?;
        source.armed = false;
        target.id = source.id;
        let installed = parent.target(&to, false)?;
        platform::verify_private(&installed)?;
        platform::verify_private(&live)?;
        parent.verify(directory)?;
        if platform::file_identity(&installed)? != target.id || !parent.matches(name, id)? {
            return Err(Error::PathChanged);
        }
        drop(installed);
        if !parent.remove(&to, target.id)? {
            return Err(Error::PathChanged);
        }
        target.armed = false;
        Ok(())
    }

    /// Patch a harness file. None represents absence, distinct from an empty
    /// file. The callback must be replayable against a newer snapshot.
    pub fn update(
        &self,
        path: &Path,
        patch: impl FnMut(Option<&[u8]>) -> Result<Vec<u8>, Error>,
    ) -> Result<(), Error> {
        self.update_resolved(path, false, patch)
    }

    /// Refuse redirection before opening or tightening a preflighted target.
    pub fn update_canonical(
        &self,
        path: &Path,
        patch: impl FnMut(Option<&[u8]>) -> Result<Vec<u8>, Error>,
    ) -> Result<(), Error> {
        self.update_resolved(path, true, patch)
    }

    fn update_resolved(
        &self,
        path: &Path,
        canonical: bool,
        mut patch: impl FnMut(Option<&[u8]>) -> Result<Vec<u8>, Error>,
    ) -> Result<(), Error> {
        let absolute = if path.is_absolute() {
            path.to_owned()
        } else {
            std::env::current_dir()?.join(path)
        };
        let mut installed = false;
        let result = self
            .apply(
                || {
                    let path = crate::paths::resolved(&absolute, None)?;
                    if canonical && path != absolute {
                        return Err(Error::PathChanged);
                    }
                    Ok(path)
                },
                None,
                |raw| patch(raw).map(Some),
                || {
                    installed = true;
                    #[cfg(feature = "cas-test-hooks")]
                    if let Some(hook) = AFTER_HARNESS_INSTALL.take() {
                        hook(&absolute);
                    }
                },
            )
            .map(drop);
        // Verification, reopening and path checks can all fail after rename.
        // Never report such failures as a definite non-installation.
        if installed {
            result.map_err(|err| Error::InstallUncertain(Box::new(err)))
        } else {
            result
        }
    }

    /// Check a harness precondition against a stable snapshot without
    /// replacing, reformatting or creating the file.
    pub fn check(
        path: &Path,
        mut validate: impl FnMut(Option<&[u8]>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if !path.is_absolute() {
            return Err(Error::InvalidDestination);
        }
        Self::default()
            .apply(
                || crate::paths::resolved(path, None),
                None,
                |raw| validate(raw).map(|()| None),
                || unreachable!(),
            )
            .map(drop)
    }

    /// Runtime files always use restricted permissions and the HostPaths
    /// boundary check for the destination and its temporary sibling.
    pub fn update_data(
        paths: &HostPaths,
        relative: &Path,
        mut patch: impl FnMut(Option<&[u8]>) -> Result<Vec<u8>, Error>,
    ) -> Result<(), Error> {
        paths.create_data_dir()?;
        Self::new(PermissionMode::EnforceRestricted)
            .apply(
                || paths.runtime_destination(relative),
                Some(paths),
                |raw| patch(raw).map(Some),
                || {},
            )
            .map(drop)
    }

    pub(crate) fn apply(
        &self,
        resolve: impl Fn() -> Result<PathBuf, Error>,
        runtime: Option<&HostPaths>,
        mut patch: impl FnMut(Option<&[u8]>) -> Result<Option<Vec<u8>>, Error>,
        after_replace: impl FnOnce(),
    ) -> Result<Option<File>, Error> {
        let path = resolve()?;
        let directory = path.parent().ok_or(Error::InvalidDestination)?;
        let name = path.file_name().ok_or(Error::InvalidDestination)?;
        // Check the resolved leaf for both harness links and runtime files.
        if name.eq_ignore_ascii_case(super::lock::LOCK_NAME) {
            return Err(Error::InvalidDestination);
        }
        let parent = platform::Parent::pin(directory)?;
        let restricted = self.mode == PermissionMode::EnforceRestricted;
        let recheck = || {
            if resolve()? != path {
                return Err(Error::PathChanged);
            }
            parent.verify(directory)
        };
        for _ in 0..=RETRIES {
            recheck()?;
            let original = open(&parent, name, restricted)?;
            if let Some(file) = &original {
                super::lock::reject_held(file)?;
                if let Some(paths) = runtime {
                    paths.reject_lock_alias(file)?;
                }
                #[cfg(windows)]
                if restricted {
                    platform::check_single_stream(file)?;
                }
                if runtime.is_some() {
                    // Never silently repair exposed credentials and then trust their bytes.
                    platform::verify_private(file)?;
                } else if restricted {
                    platform::restrict(file)?;
                }
            }
            let access = match original
                .as_ref()
                .filter(|_| !restricted)
                .map(platform::Access::snapshot)
                .transpose()
            {
                Err(Error::ConcurrentWrite) => continue,
                result => result?,
            };
            // ReplaceFileW can append parent ACEs to an unprotected DACL.
            // Install the verified sibling directly in that case.
            #[cfg(windows)]
            let direct_rename =
                restricted || access.as_ref().is_some_and(platform::Access::direct_rename);
            #[cfg(unix)]
            let direct_rename = restricted;
            #[cfg(all(unix, test))]
            tests::before_read();
            let bytes = original.as_ref().map(read).transpose()?;
            // The read may have picked up bytes written under tighter access.
            // Never pass those bytes to a patch based on the older snapshot.
            if let (Some(snapshot), Some(source)) = (&access, &original) {
                if !snapshot.still_matches(source)?
                    || !parent.matches(name, platform::file_identity(source)?)?
                {
                    continue;
                }
            }
            let expected = bytes.as_deref().map(Sha256::digest);
            let output = patch(bytes.as_deref())?;
            recheck()?;
            if let (Some(snapshot), Some(source)) = (&access, &original) {
                if !snapshot.still_matches(source)?
                    || !parent.matches(name, platform::file_identity(source)?)?
                {
                    continue;
                }
            }
            if restricted {
                let current = open(&parent, name, false)?;
                if !same_snapshot(&original, &current)? {
                    continue;
                }
                if let Some(file) = current {
                    platform::verify_private(&file)?;
                }
            }
            let Some(output) = output else {
                let current = open(&parent, name, false)?;
                if !same_snapshot(&original, &current)?
                    || current.as_ref().map(read).transpose()? != bytes
                {
                    continue;
                }
                recheck()?;
                // The directory entry can change while reading a handle.
                if !same_snapshot(&current, &open(&parent, name, false)?)? {
                    continue;
                }
                return Ok(None);
            };
            let sibling = temp_name()?;
            if let Some(paths) = runtime {
                let temp = directory.join(&sibling);
                let relative = temp
                    .strip_prefix(paths.data_dir())
                    .map_err(|_| Error::InvalidDestination)?;
                if paths.runtime_destination(relative)? != temp {
                    return Err(Error::PathChanged);
                }
            }
            // The guard outlives the writable handle, including on error.
            let mut temp;
            let mut file = parent.new_temp(&sibling)?;
            temp = Temp {
                parent: &parent,
                name: &sibling,
                id: platform::file_identity(&file)?,
                armed: true,
                #[cfg(windows)]
                cleanup: None,
            };
            platform::verify_private(&file)?;
            #[cfg(windows)]
            if restricted && original.is_some() {
                // Apply the same protected-DACL operation as on the live file
                // so their inheritance control flags also agree.
                platform::restrict(&file)?;
            }
            if restricted && runtime.is_none() {
                recheck()?;
                platform::verify_private(&file)?;
                if !parent.matches(&sibling, temp.id)? {
                    return Err(Error::PathChanged);
                }
                if let Some(live) = &original {
                    platform::verify_private(live)?;
                    if !parent.matches(name, platform::file_identity(live)?)? {
                        continue;
                    }
                    #[cfg(any(test, feature = "cas-test-hooks"))]
                    if let Some(hook) = BEFORE_RESTRICTED_WRITE.take() {
                        hook(live, &file);
                    }
                }
            }
            file.write_all(&output)?;
            file.sync_all()?;

            let current = open(&parent, name, false)?;
            if !same_snapshot(&original, &current)? {
                continue;
            }
            #[cfg(test)]
            tests::during_hash();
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

            // A hash of an open descriptor says nothing about whether the
            // live directory entry still selects that descriptor.
            recheck()?;
            platform::verify_private(&file)?;
            if !parent.matches(&sibling, temp.id)? {
                return Err(Error::PathChanged);
            }
            if let Some(live) = &current {
                let id = platform::file_identity(live)?;
                if restricted {
                    platform::verify_private(live)?;
                }
                if let Some(snapshot) = &access {
                    // Keep the sibling private through sync and hashing. Grant
                    // access only at install time, bracketing the change with
                    // checks of both the live entry and its access metadata.
                    if !parent.matches(name, id)? || !snapshot.still_matches(live)? {
                        continue;
                    }
                    #[cfg(windows)]
                    {
                        // ReplaceFileW needs exclusive access to the sibling.
                        // Before copying a policy that requires it, prove DELETE
                        // can be reopened under that policy in this parent.
                        if !direct_rename && !parent.can_reopen_for_delete(name, id, snapshot)? {
                            continue;
                        }
                        temp.cleanup = Some(file.try_clone()?);
                    }
                    snapshot.apply(&file)?;
                    sync_restored_metadata(&file)?;
                    // The first handle is at EOF. Reopen at offset zero to
                    // detect in-place saves during the blocking metadata sync.
                    let Some(fresh) = open(&parent, name, false)? else {
                        continue;
                    };
                    if platform::file_identity(&fresh)? != id
                        || Some(Sha256::digest(read(&fresh)?)) != expected
                        || !snapshot.still_matches(&fresh)?
                    {
                        continue;
                    }
                    if !parent.matches(&sibling, temp.id)? {
                        return Err(Error::PathChanged);
                    }
                }
                #[cfg(windows)]
                if direct_rename {
                    platform::check_single_stream(live)?;
                }
                if !parent.matches(name, id)? {
                    continue;
                }
            }
            drop(current);
            drop(file);
            #[cfg(all(unix, test))]
            tests::inspect_sibling(&temp, false);
            match parent.install(
                &sibling,
                name,
                original.is_some(),
                direct_rename,
                #[cfg(windows)]
                &mut temp.cleanup,
            ) {
                Err(e) if original.is_none() && e.kind() == io::ErrorKind::AlreadyExists => {
                    continue
                }
                // ReplaceFileW can fail after modifying either file.
                #[cfg(windows)]
                Err(err) if original.is_some() && !direct_rename => {
                    return Err(Error::InstallUncertain(Box::new(err.into())));
                }
                result => result?,
            }
            let installed_id = temp.id;
            temp.armed = false;
            drop(temp);
            after_replace();
            recheck()?;
            let installed = open(&parent, name, false)?.ok_or(Error::VerificationFailed)?;
            if restricted && platform::file_identity(&installed)? != installed_id {
                return Err(Error::VerificationFailed);
            }
            if restricted || original.is_none() {
                platform::verify_private(&installed)?;
            }
            if let Some(snapshot) = access {
                if platform::Access::snapshot(&installed)? != snapshot {
                    return Err(Error::VerificationFailed);
                }
            }
            // Runtime cleanup may retain this exact handle. Do not adopt
            // another writer's replacement even when its bytes match.
            return if read(&installed)? == output
                && parent.matches(name, platform::file_identity(&installed)?)?
            {
                Ok(Some(installed))
            } else {
                Err(Error::VerificationFailed)
            };
        }
        Err(Error::ConcurrentWrite)
    }
}

// The initial sync covers the private sibling's bytes. Flush restored
// permissions, ACLs and xattrs before the final live-entry checks.
fn sync_restored_metadata(file: &File) -> io::Result<()> {
    #[cfg(all(unix, test))]
    if tests::FAIL_METADATA_SYNC.take() {
        return Err(io::Error::from_raw_os_error(libc::EIO));
    }
    #[cfg(test)]
    tests::during_metadata_sync();
    file.sync_all()
}

fn same_snapshot(original: &Option<File>, current: &Option<File>) -> Result<bool, Error> {
    match (original, current) {
        (Some(a), Some(b)) => Ok(platform::file_identity(a)? == platform::file_identity(b)?),
        (None, None) => Ok(true),
        _ => Ok(false),
    }
}

fn open(parent: &platform::Parent, name: &OsStr, restricted: bool) -> Result<Option<File>, Error> {
    match parent.target(name, restricted) {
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

fn temp_name() -> Result<OsString, Error> {
    let random =
        getrandom::u64().map_err(|_| io::Error::other("cannot generate temporary name"))?;
    Ok(OsString::from(format!(
        "{PREFIX}{}-{random:016x}",
        std::process::id()
    )))
}

impl<'a> Temp<'a> {
    fn empty(parent: &'a platform::Parent, name: &'a OsStr) -> Result<Self, Error> {
        let temp;
        let file = parent.new_temp(name)?;
        temp = Self {
            parent,
            name,
            id: platform::file_identity(&file)?,
            armed: true,
            #[cfg(windows)]
            cleanup: None,
        };
        platform::verify_private(&file)?;
        Ok(temp)
    }
}

struct Temp<'a> {
    parent: &'a platform::Parent,
    name: &'a OsStr,
    id: platform::FileId,
    armed: bool,
    #[cfg(windows)]
    cleanup: Option<File>,
}
impl Drop for Temp<'_> {
    fn drop(&mut self) {
        if self.armed {
            #[cfg(windows)]
            if let Some(file) = &self.cleanup {
                let _ = platform::delete_handle(file);
                return;
            }
            #[cfg(all(unix, test))]
            tests::inspect_sibling(self, true);
            let _ = self.parent.remove(self.name, self.id);
        }
    }
}

pub(crate) fn writer_pid(name: &OsStr) -> Option<u32> {
    let (pid, random) = name.to_str()?.strip_prefix(PREFIX)?.split_once('-')?;
    let value = pid.parse::<u32>().ok()?;
    (value > 0
        && pid == value.to_string()
        && random.len() == 16
        && random.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f')))
    .then_some(value)
}

/// Sweep only canonical, trusted directories. Unknown PID status counts as live.
pub fn sweep_stale(directory: &Path) -> io::Result<usize> {
    sweep(directory, || {}).map_err(io::Error::other)
}

fn sweep(directory: &Path, before_remove: impl Fn()) -> Result<usize, Error> {
    let parent = platform::Parent::pin(directory)?;
    let mut removed = 0;
    for name in parent.names()? {
        let Some(pid) = writer_pid(&name) else {
            continue;
        };
        // Skip links, non-files and active Windows handles. Only the handle
        // obtained here supplies metadata for the age and identity checks.
        let Ok(file) = parent.target(&name, false) else {
            continue;
        };
        let old = file
            .metadata()?
            .modified()?
            .elapsed()
            .is_ok_and(|age| age > Duration::from_secs(3600));
        if old || platform::dead(pid) {
            let id = platform::file_identity(&file)?;
            before_remove();
            parent.verify(directory)?;
            if parent.remove(&name, id)? {
                removed += 1
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
#[path = "cas_tests.rs"]
mod tests;
