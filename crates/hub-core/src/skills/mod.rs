//! Skill ownership is separate from MCP entry ownership.
pub mod artifact;
pub mod linker;
pub(crate) mod pinned;
pub mod policies;
pub mod tree_hash;

use crate::{
    config::{validate_id, ConfigError},
    paths::resolved,
    permissions, Error, HostPaths,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub fn validate_name(name: &str) -> Result<(), ConfigError> {
    validate_id(name)?;
    let upper = name.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || matches!(
            upper.as_bytes(),
            [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
        )
    {
        return Err(ConfigError::Id);
    }
    Ok(())
}

pub(crate) fn plain(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    !meta.is_symlink()
}

/// All paths under a canonical root must retain their exact binding,
/// including missing leaves and reparse points.
pub fn direct(path: &Path) -> Result<(), Error> {
    if canonical_direct(path)? != path {
        return Err(Error::PathChanged);
    }
    Ok(())
}

/// Normalize an incoming spelling before storing a skill path. On Windows
/// read_link may omit the verbatim prefix that canonicalize supplies.
/// Check the original ancestors too, so a redirect cannot become a mount.
pub(crate) fn canonical_direct(path: &Path) -> Result<PathBuf, Error> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(Error::PathChanged);
    }
    let canonical = resolved(path, None)?;
    if canonical != path && !crate::paths::same_root(path, &canonical) {
        return Err(Error::PathChanged);
    }
    for part in path.ancestors() {
        match fs::symlink_metadata(part) {
            Ok(m) if !plain(&m) => return Err(Error::PathChanged),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => (),
        }
    }
    Ok(canonical)
}

pub fn harness_path(paths: &HostPaths, relative: &str) -> Result<PathBuf, Error> {
    let path = fs::canonicalize(paths.home()?)?.join(relative);
    direct(&path)?;
    paths.harness_destination(&path)
}

pub fn disjoint(a: &Path, b: &Path) -> Result<(), Error> {
    // Only a directory can contain the mount. The identity check opens
    // its first argument as a directory, even for an existing config file.
    if permissions::overlaps(a, b)? || (b.is_dir() && permissions::overlaps(b, a)?) {
        return Err(Error::InvalidSkill);
    }
    Ok(())
}

use crate::state::HarnessId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub links: BTreeMap<HarnessId, BTreeMap<String, linker::Link>>,
    pub roots: BTreeMap<HarnessId, PathBuf>,
    pub policies: BTreeMap<String, [policies::Policy; 2]>,
    pub tracked_antigravity_excludes: BTreeSet<String>,
    pub tracked_codex_disables: BTreeSet<String>,
    pub codex_config: Option<PathBuf>,
    pub gemini_config: Option<PathBuf>,
    pub created_exclude: bool,
    pub created_gemini_file: bool,
    pub created_codex_file: bool,
    pub codex_separator: bool,
    // Only owned entries and their ordinal within the original sequence.
    // No sibling keys, comments or arbitrary config bytes enter the journal.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub codex_slots: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub gemini_slots: BTreeMap<String, usize>,
}
impl State {
    pub fn empty(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct ManifestUndo {
    pub before: Option<String>,
    pub after: Option<String>,
    // Byte positions and removed generated syntax only (including separators).
    pub insertions: Vec<(usize, String)>,
    // Generated additions need only offsets and lengths to undo.
    #[serde(default)]
    pub deletions: Vec<(usize, usize)>,
}

#[derive(Serialize, Deserialize)]
pub struct Change {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub undo: BTreeMap<HarnessId, ManifestUndo>,
    pub before: State,
    pub after: State,
}

#[derive(Serialize, Deserialize)]
pub struct Pending {
    // Only the live rollback's inverse. The sync journal remains immutable.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rollback_undo: BTreeMap<HarnessId, ManifestUndo>,
    #[serde(default)]
    pub identities: BTreeMap<PathBuf, pinned::Entry>,
    /// Steps are derived deterministically from the validated journal.
    /// Fingerprints never contain the surrounding document or skill body.
    pub files: BTreeMap<PathBuf, [Option<String>; 2]>,
    pub completed: usize,
    pub in_flight: Option<usize>,
    pub total: usize,
    pub tx_id: String,
    pub rollback: bool,
}

/// Only remove a generated file if it still has the expected contents and
/// identity. Parent::remove never follows links or removes a replacement.
pub fn remove_generated(
    store: &mut crate::state::Store,
    path: &Path,
    expected: &[u8],
) -> Result<(), Error> {
    let parent = pinned::Dir::parent(path)?;
    let name = pinned::leaf(path)?;
    let entry = parent.entry(name)?;
    if parent.read(name, entry)? != expected {
        return Err(Error::ConcurrentWrite);
    }
    artifact::isolate(path, entry, None, Some(expected), Some(store))
}

pub(crate) fn source_names(path: &Path) -> Result<Vec<String>, Error> {
    let dir = pinned::Dir::new(path)?;
    let mut names = Vec::new();
    for name in dir.names()? {
        match dir.entry(&name)?.kind {
            pinned::Kind::Link => return Err(Error::InvalidSkill),
            pinned::Kind::File => continue,
            pinned::Kind::Directory => {
                names.push(name.into_string().map_err(|_| Error::InvalidSkill)?)
            }
        }
    }
    dir.verify()?;
    Ok(names)
}

pub fn read_file(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    direct(path)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    let parent = pinned::Dir::parent(path)?;
    let name = pinned::leaf(path)?;
    let entry = parent.entry(name)?;
    Ok(Some(parent.read(name, entry)?))
}

pub fn preflight_parent(path: &Path) -> Result<(), Error> {
    let parent = path.parent().ok_or(Error::InvalidSkill)?;
    direct(parent)?;
    for dir in parent.ancestors() {
        if dir.try_exists()? {
            let pinned = pinned::Dir::new(dir)?;
            #[cfg(unix)]
            {
                use rustix::fs::{accessat, Access, AtFlags};
                accessat(
                    pinned.pin.dir(),
                    ".",
                    Access::WRITE_OK | Access::EXEC_OK,
                    AtFlags::empty(),
                )
                .map_err(io::Error::from)?;
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                use windows_sys::Win32::Storage::FileSystem::*;
                drop(pinned);
                let handle = fs::File::options()
                    .access_mode(FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY | FILE_READ_ATTRIBUTES)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(dir)?;
                let id = permissions::platform::file_identity(&handle)?;
                drop(handle);
                let pinned = pinned::Dir::new(dir)?;
                if permissions::platform::file_identity(pinned.pin.dir())? != id {
                    return Err(Error::PathChanged);
                }
                return pinned.verify();
            }
            #[cfg(unix)]
            return pinned.verify();
        }
    }
    Err(Error::InvalidSkill)
}

pub fn make_dir(path: &Path) -> Result<(), Error> {
    pinned::Dir::parent(path)?.mkdir(pinned::leaf(path)?)
}

pub fn remove_empty(store: &mut crate::state::Store, path: &Path) -> Result<(), Error> {
    let dir = pinned::Dir::parent(path)?;
    let name = pinned::leaf(path)?;
    let entry = dir.entry(name)?;
    let pending = store
        .ledger
        .pending_skills
        .as_ref()
        .ok_or(Error::InvalidState)?;
    if pending.identities.get(path) != Some(&entry) || entry.kind != pinned::Kind::Directory {
        return Err(Error::PathChanged);
    }
    if pinned::Dir::new(path)?.names()?.is_empty() {
        artifact::isolate(
            path,
            entry,
            Some(&tree_hash::Snapshot::default()),
            None,
            Some(store),
        )?;
    }
    Ok(())
}

pub fn fingerprint(bytes: Option<&[u8]>) -> Option<String> {
    use sha2::{Digest, Sha256};
    bytes.map(|b| format!("{:x}", Sha256::digest(b)))
}

pub fn backup(paths: &HostPaths, tx: &str, id: HarnessId, name: &str) -> Result<PathBuf, Error> {
    validate_id(tx)?;
    validate_name(name)?;
    let relative = Path::new("backups").join(format!("{tx}.{}.{name}.copy", id.name()));
    let path = paths.destination(&relative)?;
    if path != paths.data_dir().join(relative) {
        return Err(Error::PathChanged);
    }
    direct(&path)?;
    Ok(path)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn link_target_canonicalizes_spelling_without_accepting_redirects() {
        let tmp = crate::private_tempdir();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let mount = root.join("kit");
        let alias = root.join("alias");
        fs::create_dir_all(mount.join("demo")).unwrap();
        #[cfg(windows)]
        junction::create(&mount, &alias).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&mount, &alias).unwrap();

        let payload = fs::read_link(&alias).unwrap();
        assert_eq!(
            canonical_direct(&payload).unwrap().as_os_str(),
            mount.as_os_str()
        );
        for indirect in [alias.clone(), alias.join("demo"), alias.join("missing")] {
            assert!(matches!(
                canonical_direct(&indirect),
                Err(Error::PathChanged)
            ));
        }
    }

    #[test]
    fn portable_names() {
        for bad in [
            "",
            "..",
            "A/B",
            "a\\b",
            "a..b",
            "x.",
            "x ",
            "a\n",
            "con",
            "pRn",
            "Aux",
            "nul",
            "LPT9",
            "com1",
            &"x".repeat(65),
        ] {
            assert!(validate_name(bad).is_err());
        }
        for good in ["a", "sql-review", "com10", "Lpt0"] {
            validate_name(good).unwrap()
        }
    }
}

#[cfg(all(test, unix))]
mod swaps;
#[cfg(feature = "cas-test-hooks")]
thread_local! {
    pub static INTERRUPT_AFTER:std::cell::Cell<Option<usize>>=const{std::cell::Cell::new(None)};
}
#[cfg(feature = "cas-test-hooks")]
pub fn interrupt() -> Result<(), Error> {
    if let Some(count) = INTERRUPT_AFTER.take() {
        if count == 1 {
            return Err(Error::ConcurrentWrite);
        }
        INTERRUPT_AFTER.set(Some(count - 1));
    }
    Ok(())
}
#[cfg(feature = "cas-test-hooks")]
thread_local! {
    pub static FORCE_COPY:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
    pub static FAIL_AT:std::cell::Cell<Option<&'static str>>=const{std::cell::Cell::new(None)};
}
#[cfg(feature = "cas-test-hooks")]
pub fn fail_at(point: &str) -> Result<(), Error> {
    if FAIL_AT.get() == Some(point) {
        FAIL_AT.set(None);
        return Err(Error::ConcurrentWrite);
    }
    Ok(())
}
