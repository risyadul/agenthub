use super::{
    direct,
    tree_hash::{self, digest, native, tree_hash},
};
use crate::Error;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Symlink,
    Junction,
    ManagedCopy { hash: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub source: PathBuf,
    pub tier: Tier,
}

#[cfg(unix)]
use std::os::unix::fs::symlink as symlink_dir;
#[cfg(windows)]
use std::os::windows::fs::symlink_dir;

#[cfg(windows)]
fn unlink(path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the buffer is NUL-terminated and remains live for this call.
    if unsafe { windows_sys::Win32::Storage::FileSystem::RemoveDirectoryW(wide.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
#[cfg(unix)]
fn unlink(path: &Path) -> io::Result<()> {
    fs::remove_file(path)
}

fn parent(path: &Path) -> Result<&Path, Error> {
    let dir = path.parent().ok_or(Error::InvalidSkill)?;
    direct(dir)?;
    Ok(dir)
}

pub fn absent(path: &Path) -> Result<(), Error> {
    let dir = parent(path)?;
    if dir.try_exists()? {
        let name = path.file_name().ok_or(Error::InvalidSkill)?;
        for entry in fs::read_dir(dir)? {
            if entry?.file_name().eq_ignore_ascii_case(name) {
                return Err(Error::SkillConflict);
            }
        }
    }
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
        Ok(_) => Err(Error::SkillConflict),
    }
}

/// Probe only at apply time so the actual tier can be journaled before
/// publishing any skill. Never probe or create a file in the source.
pub fn probe(source: &Path, root: &Path) -> Result<Tier, Error> {
    probe_with(source, root, |src, dst| symlink_dir(src, dst))
}

fn probe_with(
    source: &Path,
    root: &Path,
    symlink: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Result<Tier, Error> {
    direct(root)?;
    direct(source)?;
    let path = root.join(format!(
        ".agenthub-probe-{:016x}",
        getrandom::u64().map_err(|_| Error::InvalidState)?
    ));
    #[cfg(all(test, unix))]
    super::swaps::hit("probe", root);
    let tier = match symlink(source, &path) {
        Ok(()) => Tier::Symlink,
        #[cfg(windows)]
        Err(e) if e.raw_os_error() == Some(1314) => {
            match junction::create(source, &path) {
                Ok(()) => Tier::Junction,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(e.into()),
                Err(_) => {
                    // On non-NTFS volumes FSCTL_SET_REPARSE_POINT can fail
                    // after creation of the empty probe directory.
                    if path.try_exists()? {
                        fs::remove_dir(path)?
                    }
                    return Ok(Tier::ManagedCopy {
                        hash: tree_hash(source)?,
                    });
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(e.into()),
        Err(_) => {
            return Ok(Tier::ManagedCopy {
                hash: tree_hash(source)?,
            })
        }
    };
    unlink(&path)?;
    Ok(tier)
}

pub fn copy(source: &Path, target: &Path, expected: &str) -> Result<(), Error> {
    let tree = tree_hash::read(source)?;
    if digest(&tree) != expected {
        return Err(Error::SkillConflict);
    }
    absent(target)?;
    #[cfg(all(test, unix))]
    super::swaps::hit("install", target);
    fs::create_dir(target)?;
    for (key, content) in tree {
        let path = native(target, &key);
        parent(&path)?;
        if let Some(bytes) = content {
            let mut file = fs::File::create_new(&path)?;
            #[cfg(all(test, unix))]
            if super::swaps::hit("write", &path) {
                return Err(Error::ConcurrentWrite);
            }
            file.write_all(&bytes)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(native(source, &key))?.permissions().mode();
                file.set_permissions(fs::Permissions::from_mode(0o600 | (mode & 0o100)))?;
            }
        } else {
            fs::create_dir(path)?
        }
    }
    if tree_hash(target)? != expected {
        return Err(Error::VerificationFailed);
    }
    Ok(())
}

pub fn remove_copy(path: &Path, expected: &str) -> Result<(), Error> {
    let tree = tree_hash::read(path)?;
    if digest(&tree) != expected {
        return Err(Error::SkillConflict);
    }
    // Only remove the inventoried entries, children first. No recursive
    // deletion primitive is ever given a potentially redirected directory.
    for (key, content) in tree.into_iter().rev() {
        let file = native(path, &key);
        direct(&file)?;
        #[cfg(all(test, unix))]
        super::swaps::hit("prune", path);
        if content.is_some() {
            fs::remove_file(file)?
        } else {
            fs::remove_dir(file)?
        }
    }
    fs::remove_dir(path)?;
    Ok(())
}

impl Link {
    pub fn verify(&self, path: &Path) -> Result<(), Error> {
        let dir = parent(path)?;
        let name = path.file_name().ok_or(Error::InvalidSkill)?;
        for entry in fs::read_dir(dir)? {
            let live = entry?.file_name();
            if live.eq_ignore_ascii_case(name) && live != name {
                return Err(Error::SkillConflict);
            }
        }
        if let Tier::ManagedCopy { hash } = &self.tier {
            direct(path)?;
            if tree_hash(path)? != *hash {
                return Err(Error::SkillConflict);
            }
            return Ok(());
        }
        let meta = fs::symlink_metadata(path)?;
        let kind = match self.tier {
            Tier::Symlink => meta.is_symlink(),
            #[cfg(windows)]
            Tier::Junction => junction::exists(path)?,
            _ => false,
        };
        if !kind {
            return Err(Error::SkillConflict);
        }
        let actual = fs::read_link(path)?;
        if !actual.is_absolute() {
            return Err(Error::SkillConflict);
        }
        // Canonicalize both Windows spellings, including verbatim paths.
        if actual != self.source
            && (!cfg!(windows) || crate::paths::resolved(&actual, None)? != self.source)
        {
            return Err(Error::SkillConflict);
        }
        Ok(())
    }

    pub fn install(&self, path: &Path) -> Result<(), Error> {
        direct(&self.source)?;
        if !matches!(
            tree_hash::read(&self.source)?.get("SKILL.md"),
            Some(Some(_))
        ) {
            return Err(Error::InvalidSkill);
        }
        absent(path)?;
        match &self.tier {
            Tier::Symlink => symlink_dir(&self.source, path)?,
            #[cfg(windows)]
            Tier::Junction => junction::create(&self.source, path)?,
            #[cfg(unix)]
            Tier::Junction => return Err(Error::InvalidState),
            Tier::ManagedCopy { hash } => copy(&self.source, path, hash)?,
        }
        self.verify(path)
    }

    pub fn remove(&self, path: &Path) -> Result<(), Error> {
        self.verify(path)?;
        if let Tier::ManagedCopy { hash } = &self.tier {
            return remove_copy(path, hash);
        }
        #[cfg(all(test, unix))]
        super::swaps::hit("unlink", path);
        Ok(unlink(path)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn roundtrip(forced: Option<Tier>) {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let src = root.join("src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("SKILL.md"), "body").unwrap();
        let dst = root.join("dst");
        let tier = forced.unwrap_or_else(|| probe(&src, &root).unwrap());
        let link = Link {
            source: src.clone(),
            tier,
        };
        link.install(&dst).unwrap();
        link.remove(&dst).unwrap();
        assert_eq!(fs::read(src.join("SKILL.md")).unwrap(), b"body");
        assert!(!dst.exists());
    }
    #[test]
    fn native_link_keeps_source() {
        roundtrip(None)
    }
    #[cfg(windows)]
    #[test]
    fn ntfs_junction_remove_directory_w_keeps_source() {
        roundtrip(Some(Tier::Junction))
    }
    #[test]
    fn unsupported_symlinks_fall_back_to_hash_tracked_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let src = root.join("src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("SKILL.md"), "body").unwrap();
        let tier = probe_with(&src, &root, |_, _| Err(io::ErrorKind::Unsupported.into())).unwrap();
        assert_eq!(
            tier,
            Tier::ManagedCopy {
                hash: tree_hash(&src).unwrap()
            }
        );
        #[cfg(windows)]
        assert_eq!(
            probe_with(&src, &root, |_, _| Err(io::Error::from_raw_os_error(1314))).unwrap(),
            Tier::Junction
        );
        roundtrip(Some(tier));
    }

    #[test]
    fn copy_drift_blocks_delete_and_overwrite() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let source = root.join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("SKILL.md"), "one").unwrap();
        let hash = tree_hash(&source).unwrap();
        let dst = root.join("dst");
        let link = Link {
            source,
            tier: Tier::ManagedCopy { hash },
        };
        link.install(&dst).unwrap();
        fs::write(dst.join("SKILL.md"), "two").unwrap();
        assert!(link.remove(&dst).is_err());
        assert!(link.install(&dst).is_err());
        assert_eq!(fs::read(dst.join("SKILL.md")).unwrap(), b"two");
    }
}
