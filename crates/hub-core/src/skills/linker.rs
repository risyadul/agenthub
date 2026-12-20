use super::{
    direct,
    tree_hash::{self, digest, native, tree_hash},
};
use crate::Error;
use serde::{Deserialize, Serialize};
use std::{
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

use super::artifact::{self, Artifact, Tracking};
use super::pinned::{leaf, Dir, Entry, Kind};
use crate::state::Store;

fn parent(path: &Path) -> Result<&Path, Error> {
    let dir = path.parent().ok_or(Error::InvalidSkill)?;
    direct(dir)?;
    Ok(dir)
}

pub fn absent(path: &Path) -> Result<(), Error> {
    let dir = parent(path)?;
    if dir.try_exists()? {
        let name = path.file_name().ok_or(Error::InvalidSkill)?;
        for entry in Dir::new(dir)?.names()? {
            if entry.eq_ignore_ascii_case(name) {
                return Err(Error::SkillConflict);
            }
        }
    }
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
        Ok(_) => Err(Error::SkillConflict),
    }
}

/// Probe only at apply time so the actual tier can be journaled before
/// publishing any skill. Never probe or create a file in the source.
pub fn probe(source: &Path, root: &Path) -> Result<Tier, Error> {
    #[cfg(feature = "cas-test-hooks")]
    if super::FORCE_COPY.take() {
        return Ok(Tier::ManagedCopy {
            hash: tree_hash(source)?,
        });
    }
    probe_with(source, root, |dir, name| dir.symlink(source, name))
}

fn probe_with(
    source: &Path,
    root: &Path,
    symlink: impl FnOnce(&Dir, &std::ffi::OsStr) -> io::Result<()>,
) -> Result<Tier, Error> {
    let pin = Dir::new(root)?;
    direct(source)?;
    let path = root.join(format!(
        ".agenthub-probe-{:016x}",
        getrandom::u64().map_err(|_| Error::InvalidState)?
    ));
    #[cfg(all(test, unix))]
    super::swaps::hit("probe", root);
    pin.verify()?;
    let name = leaf(&path)?;
    let tier = match symlink(&pin, name) {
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
                        let entry = pin.entry(name)?;
                        if entry.kind != Kind::Directory {
                            return Err(Error::PathChanged);
                        }
                        pin.unlink(name, entry)?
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
    let link = Link {
        source: source.to_owned(),
        tier: tier.clone(),
    };
    let entry = pin.entry(name)?;
    link.verify(&path)?;
    pin.unlink(name, entry)?;
    Ok(tier)
}

pub fn copy(source: &Path, target: &Path, expected: &str) -> Result<(), Error> {
    copy_tracked(None, source, target, expected)
}

pub fn copy_tracked(
    mut tracking: Option<&mut Store>,
    source: &Path,
    target: &Path,
    expected: &str,
) -> Result<(), Error> {
    let original = tree_hash::snapshot(source)?;
    if digest(&original.tree) != expected {
        return Err(Error::SkillConflict);
    }
    absent(target)?;
    let anchor = Dir::parent(target)?;
    #[cfg(all(test, unix))]
    super::swaps::hit("install", target);
    let mut artifact = Artifact::reserve(target, &anchor, None, &mut tracking)?;
    let stage = artifact.path()?;
    let result = (|| -> Result<(), Error> {
        let workspace = Dir::parent(&stage)?;
        let temp = leaf(&stage)?;
        workspace.mkdir(temp)?;
        #[cfg(feature = "cas-test-hooks")]
        super::fail_at("copy-root").expect("simulate restart");
        let created = workspace.entry(temp)?;
        if let Err(error) = artifact.root_created(created, &mut tracking) {
            workspace.unlink(temp, created)?;
            return Err(error);
        }
        for (key, content) in original.tree {
            workspace.check(temp, created)?;
            let path = native(&stage, &key);
            let parent = Dir::parent(&path)?;
            let name = leaf(&path)?;
            if let Some(bytes) = content {
                artifact.intend(&key, &parent, Kind::File, &mut tracking)?;
                let mut file = parent.pin.new_temp(name)?;
                #[cfg(feature = "cas-test-hooks")]
                super::fail_at("created-file").expect("simulate restart");
                let id = crate::permissions::platform::file_identity(&file)?;
                let entry = Entry {
                    kind: Kind::File,
                    id,
                };
                if let Err(error) = artifact.child(&key, entry, &mut tracking) {
                    #[cfg(windows)]
                    crate::permissions::platform::delete_handle(&file)?;
                    #[cfg(unix)]
                    parent.unlink(name, entry)?;
                    return Err(error);
                }
                #[cfg(all(test, unix))]
                if super::swaps::hit("write", &path) {
                    file.write_all(&bytes[..bytes.len() / 2])?;
                    super::swaps::hit("partial", &path);
                    return Err(Error::ConcurrentWrite);
                }
                file.write_all(&bytes)?;
                #[cfg(feature = "cas-test-hooks")]
                super::fail_at("write")?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let src = native(source, &key);
                    let p = Dir::parent(&src)?;
                    let input = p.pin.target(name, false)?;
                    if crate::permissions::platform::file_identity(&input)?
                        != original.entries[&key].id
                    {
                        return Err(Error::PathChanged);
                    }
                    if input.metadata()?.permissions().mode() & 0o100 != 0 {
                        file.set_permissions(std::fs::Permissions::from_mode(0o700))?;
                    }
                }
                file.sync_all()?;
                parent.verify()?;
            } else {
                artifact.intend(&key, &parent, Kind::Directory, &mut tracking)?;
                parent.mkdir(name)?;
                #[cfg(feature = "cas-test-hooks")]
                super::fail_at("created-dir").expect("simulate restart");
                let entry = parent.entry(name)?;
                if let Err(error) = artifact.child(&key, entry, &mut tracking) {
                    parent.unlink(name, entry)?;
                    return Err(error);
                }
            }
        }
        let staged = tree_hash::snapshot(&stage)?;
        artifact.finished_copy(&staged)?;
        if digest(&staged.tree) != expected {
            return Err(Error::VerificationFailed);
        }
        Ok(())
    })();
    if let Err(error) = result {
        // Leave an identity-bound cleanup record if cleanup itself fails.
        artifact.cleanup(&mut tracking)?;
        return Err(error);
    }
    artifact.publish(&anchor, &mut tracking)
}

pub fn preflight_removal(path: &Path, expected: &str) -> Result<(), Error> {
    let original = tree_hash::snapshot(path)?;
    if digest(&original.tree) != expected {
        return Err(Error::SkillConflict);
    }
    artifact::writable(path, &original)
}

pub fn remove_copy(path: &Path, expected: &str) -> Result<(), Error> {
    remove_captured(path, expected, artifact::identity(path)?, None)
}
pub(crate) fn remove_backup(store: &mut Store, path: &Path, expected: &str) -> Result<(), Error> {
    remove_captured(path, expected, artifact::identity(path)?, Some(store))
}
fn remove_captured(
    path: &Path,
    expected: &str,
    entry: Entry,
    tracking: Tracking,
) -> Result<(), Error> {
    let original = tree_hash::snapshot(path)?;
    if entry.kind != Kind::Directory || digest(&original.tree) != expected {
        return Err(Error::SkillConflict);
    }
    #[cfg(all(test, unix))]
    super::swaps::hit("prune", path);
    artifact::isolate(path, entry, Some(&original), None, tracking)
}

/// Classify an existing link without creating a probe. Reject other
/// Windows reparse points even when they expose a readable target.
pub(crate) fn live_tier(path: &Path) -> Result<Tier, Error> {
    #[cfg(windows)]
    if junction::exists(path)? {
        return Ok(Tier::Junction);
    }
    if std::fs::symlink_metadata(path)?.is_symlink() {
        Ok(Tier::Symlink)
    } else {
        Err(Error::SkillConflict)
    }
}

impl Link {
    /// Only a confirmed missing destination makes a managed-copy inverse
    /// stale. Preserve failures reading nested files, backups and journals.
    pub fn verify_preflight(&self, path: &Path, rollback: bool) -> Result<(), Error> {
        match self.verify(path) {
            Err(Error::Io(e))
                if rollback
                    && matches!(self.tier, Tier::ManagedCopy { .. })
                    && e.kind() == io::ErrorKind::NotFound
                    && std::fs::symlink_metadata(path)
                        .is_err_and(|err| err.kind() == io::ErrorKind::NotFound) =>
            {
                Err(Error::SkillConflict)
            }
            result => result,
        }
    }

    pub fn verify(&self, path: &Path) -> Result<(), Error> {
        let dir = parent(path)?;
        let name = path.file_name().ok_or(Error::InvalidSkill)?;
        for entry in Dir::new(dir)?.names()? {
            let live = entry;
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
        let pinned = Dir::new(dir)?;
        let entry = pinned.entry(name)?;
        if entry.kind != Kind::Link {
            return Err(Error::SkillConflict);
        }
        if live_tier(path)? != self.tier {
            return Err(Error::SkillConflict);
        }
        let actual = pinned.read_link(name)?;
        pinned.check(name, entry)?;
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
        self.install_tracked(None, path)
    }
    pub fn install_tracked(
        &self,
        mut tracking: Option<&mut Store>,
        path: &Path,
    ) -> Result<(), Error> {
        direct(&self.source)?;
        if !matches!(
            tree_hash::read(&self.source)?.get("SKILL.md"),
            Some(Some(_))
        ) {
            return Err(Error::InvalidSkill);
        }
        absent(path)?;
        let pinned = Dir::parent(path)?;
        if let Tier::ManagedCopy { hash } = &self.tier {
            return copy_tracked(tracking, &self.source, path, hash);
        }
        let mut artifact = Artifact::reserve(path, &pinned, Some(&self.source), &mut tracking)?;
        let stage = artifact.path()?;
        let result = (|| -> Result<(), Error> {
            let workspace = Dir::parent(&stage)?;
            let temp = leaf(&stage)?;
            match &self.tier {
                Tier::Symlink => workspace.symlink(&self.source, temp)?,
                #[cfg(windows)]
                Tier::Junction => junction::create(&self.source, &stage)?,
                _ => return Err(Error::InvalidState),
            }
            #[cfg(feature = "cas-test-hooks")]
            super::fail_at("link-root").expect("simulate restart");
            let entry = workspace.entry(temp)?;
            if let Err(error) = artifact.root_created(entry, &mut tracking) {
                workspace.unlink(temp, entry)?;
                return Err(error);
            }
            self.verify(&stage)
        })();
        if let Err(error) = result {
            artifact.cleanup(&mut tracking)?;
            return Err(error);
        }
        artifact.publish(&pinned, &mut tracking)?;
        self.verify(path)
    }

    pub fn remove(&self, path: &Path) -> Result<(), Error> {
        self.remove_tracked(None, path)
    }
    pub fn remove_tracked(&self, tracking: Option<&mut Store>, path: &Path) -> Result<(), Error> {
        let pin = Dir::parent(path)?;
        let name = leaf(path)?;
        let entry = pin.entry(name)?;
        if let Some(store) = &tracking {
            let pending = store
                .ledger
                .pending_skills
                .as_ref()
                .ok_or(Error::InvalidState)?;
            if pending.identities.get(path) != Some(&entry) {
                return Err(Error::SkillConflict);
            }
        }
        self.verify(path)?;
        pin.check(name, entry)?;
        if let Tier::ManagedCopy { hash } = &self.tier {
            return remove_captured(path, hash, entry, tracking);
        }
        #[cfg(all(test, unix))]
        super::swaps::hit("unlink", path);
        artifact::isolate(path, entry, None, None, tracking)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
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
    fn adopt_r1_warn_001_external_junction() {
        use crate::{
            adopt::skills::Skills,
            config::{Config, Kind},
            state::{HarnessId, Store},
            HostEnv, HostPaths,
        };
        let tmp = crate::private_tempdir();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let paths = HostPaths::resolve(&HostEnv::isolated(&root)).unwrap();
        let source = root.join("kit/skills/demo");
        let dest = root.join(".claude/skills/demo");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("SKILL.md"), "body").unwrap();
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        junction::create(&source, &dest).unwrap();
        assert_eq!(live_tier(&dest).unwrap(), Tier::Junction);
        let mut hub = Config::parse(Kind::Hub, "schema_version = 1").unwrap();
        let id = HarnessId::Claude;
        let plan = Skills::plan(&paths, &mut hub, &[id].into()).unwrap();
        assert!(!paths.data_dir().exists());
        let mut store = Store::open(&paths).unwrap();
        plan.apply(&paths, &mut store).unwrap();
        let link = &store.ledger.skills.links[&id]["demo"];
        assert_eq!(link.tier, Tier::Junction);
        link.verify(&dest).unwrap();
        assert_eq!(fs::read(source.join("SKILL.md")).unwrap(), b"body");
    }

    #[cfg(windows)]
    mod dangling_junctions {
        use crate::{
            adopt::skills::Skills,
            config::{Config, Kind},
            skills::canonical_direct,
            state::HarnessId,
            Error, HostEnv, HostPaths,
        };
        use std::{
            fs,
            io::ErrorKind,
            path::{Component, Path, PathBuf, Prefix},
        };

        fn dangling(root: &Path, name: &str) -> PathBuf {
            let target = root.join(name);
            let dir = root.join(".claude").join("skills");
            let link = dir.join(name);
            fs::create_dir_all(dir).unwrap();
            fs::create_dir(&target).unwrap();
            junction::create(&target, &link).unwrap();
            fs::remove_dir(&target).unwrap();

            // Exercise the short DOS spelling returned by read_link, even
            // though discovery stores a verbatim path for the missing leaf.
            let raw = fs::read_link(&link).unwrap();
            assert!(raw.is_absolute());
            assert!(matches!(raw.components().next(),
                Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_))));
            let canonical = canonical_direct(&raw).unwrap();
            assert!(matches!(canonical.components().next(),
                Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::VerbatimDisk(_))));
            assert_eq!(canonical.as_os_str(), target.as_os_str());
            assert!(crate::paths::same_root(&raw, &canonical));
            link
        }

        fn scan(paths: &HostPaths) -> Skills {
            let mut hub = Config::parse(Kind::Hub, "schema_version = 1").unwrap();
            Skills::plan(paths, &mut hub, &[HarnessId::Claude].into()).unwrap()
        }

        #[test]
        fn cleanup_removes_only_the_selected_junction() {
            let home = crate::private_tempdir();
            let root = fs::canonicalize(home.path()).unwrap();
            let paths = HostPaths::resolve(&HostEnv::isolated(&root)).unwrap();
            let one = dangling(&root, "one");
            let two = dangling(&root, "two");
            let remaining = fs::read_link(&two).unwrap();
            let mut plan = scan(&paths);
            assert_eq!(
                plan.dangling,
                [("claude", "one".into()), ("claude", "two".into())].into()
            );
            plan.cleanup(&paths, &[("claude".into(), "one".into())])
                .unwrap();
            assert_eq!(
                fs::symlink_metadata(one).unwrap_err().kind(),
                ErrorKind::NotFound
            );
            assert_eq!(fs::read_link(two).unwrap(), remaining);
            for name in ["one", "two"] {
                assert_eq!(
                    fs::symlink_metadata(root.join(name)).unwrap_err().kind(),
                    ErrorKind::NotFound
                );
            }
            assert_eq!(scan(&paths).dangling, [("claude", "two".into())].into());
        }

        #[test]
        fn cleanup_refuses_a_repaired_junction() {
            let home = crate::private_tempdir();
            let root = fs::canonicalize(home.path()).unwrap();
            let paths = HostPaths::resolve(&HostEnv::isolated(&root)).unwrap();
            let link = dangling(&root, "one");
            let mut plan = scan(&paths);
            assert_eq!(plan.dangling, [("claude", "one".into())].into());
            fs::create_dir(root.join("one")).unwrap();
            assert!(matches!(
                plan.cleanup(&paths, &[("claude".into(), "one".into())]),
                Err(Error::SkillConflict)
            ));
            assert!(junction::exists(&link).unwrap());
            assert_eq!(fs::canonicalize(link).unwrap(), root.join("one"));
        }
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
