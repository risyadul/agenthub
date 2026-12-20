//! A skill transaction operates on one sibling at a time. Record its identity
//! before publishing or isolating, and retain evidence until cleanup finishes.
//! The original path is supplied again by the validated transaction or prune.
use super::{
    fingerprint,
    pinned::{leaf, sibling, Dir, Entry, Kind},
    preflight_parent,
    tree_hash::{native, snapshot, Snapshot},
};
use crate::{state::Store, Error};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
enum Phase {
    Writing,
    Publishing,
    Isolating,
    Cleaning,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Artifact {
    pub destination: PathBuf,
    sibling: String,
    root: Entry,
    phase: Phase,
    // Only relative names, identities and fingerprints, never file contents.
    children: BTreeMap<String, (Entry, Option<String>)>,
    file_hash: Option<String>,
}

pub(super) type Tracking<'a, 's> = Option<&'a mut Store<'s>>;

pub fn identity(path: &Path) -> Result<Entry, Error> {
    Dir::parent(path)?.entry(leaf(path)?)
}

fn present(path: &Path) -> Result<bool, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub fn check_claim(store: &Store<'_>, path: &Path) -> Result<(), Error> {
    let pending = store
        .ledger
        .pending_skills
        .as_ref()
        .ok_or(Error::InvalidState)?;
    if present(path)? && pending.identities.get(path) != Some(&identity(path)?) {
        return Err(Error::SkillConflict);
    }
    Ok(())
}

pub(super) fn writable(path: &Path, tree: &Snapshot) -> Result<(), Error> {
    fn check(dir: &Path) -> Result<(), Error> {
        preflight_parent(&dir.join("child"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Even a privileged process respects an explicitly read-only tree.
            if Dir::new(dir)?.pin.dir().metadata()?.permissions().mode() & 0o222 == 0 {
                return Err(Error::InsecurePermissions);
            }
        }
        Ok(())
    }
    check(path)?;
    for (key, entry) in &tree.entries {
        if entry.kind == Kind::Directory {
            check(&native(path, key))?;
        }
    }
    Ok(())
}

impl Artifact {
    pub(super) fn new(destination: &Path, temp: &Path, root: Entry) -> Result<Self, Error> {
        Ok(Self {
            destination: destination.into(),
            sibling: leaf(temp)?.to_str().ok_or(Error::InvalidSkill)?.into(),
            root,
            phase: Phase::Writing,
            children: BTreeMap::new(),
            file_hash: None,
        })
    }

    fn path(&self) -> Result<PathBuf, Error> {
        if !self
            .sibling
            .strip_prefix(".agenthub-skill-")
            .is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(Error::InvalidState);
        }
        Ok(self.destination.with_file_name(&self.sibling))
    }

    pub(super) fn record(&self, tracking: &mut Tracking<'_, '_>) -> Result<(), Error> {
        if let Some(store) = tracking {
            if store.ledger.skill_artifact.as_ref().is_some_and(|a| {
                a.sibling != self.sibling
                    || a.destination != self.destination
                    || a.root != self.root
            }) {
                return Err(Error::InvalidState);
            }
            store.ledger.skill_artifact = Some(self.clone());
            store.save()?;
        }
        Ok(())
    }

    pub(super) fn child(
        &mut self,
        key: &str,
        entry: Entry,
        tracking: &mut Tracking<'_, '_>,
    ) -> Result<(), Error> {
        self.children.insert(key.into(), (entry, None));
        self.record(tracking)
    }

    fn clear(&self, tracking: &mut Tracking<'_, '_>) -> Result<(), Error> {
        if let Some(store) = tracking {
            if store
                .ledger
                .skill_artifact
                .as_ref()
                .is_none_or(|a| a.sibling != self.sibling || a.root != self.root)
            {
                return Err(Error::InvalidState);
            }
            if self.phase == Phase::Cleaning {
                if let Some(pending) = store.ledger.pending_skills.as_mut() {
                    pending.identities.remove(&self.destination);
                }
            }
            store.ledger.skill_artifact = None;
            store.save()?;
        }
        Ok(())
    }

    pub(super) fn finished_copy(&mut self, tree: &Snapshot) -> Result<(), Error> {
        self.verify_children(tree, true)?;
        for (key, (_, hash)) in &mut self.children {
            *hash = fingerprint(tree.tree[key].as_deref());
        }
        Ok(())
    }

    pub(super) fn publish(
        &mut self,
        anchor: &Dir,
        tracking: &mut Tracking<'_, '_>,
    ) -> Result<(), Error> {
        let temp = self.path()?;
        anchor.check(leaf(&temp)?, self.root)?;
        self.phase = Phase::Publishing;
        if let Some(store) = tracking {
            let pending = store
                .ledger
                .pending_skills
                .as_mut()
                .ok_or(Error::InvalidState)?;
            pending
                .identities
                .insert(self.destination.clone(), self.root);
        }
        self.record(tracking)?;
        #[cfg(feature = "cas-test-hooks")]
        super::fail_at("staged")?;
        anchor.check(leaf(&temp)?, self.root)?;
        if let Err(error) = anchor.rename(leaf(&temp)?, leaf(&self.destination)?) {
            self.cleanup(tracking)?;
            return Err(error);
        }
        anchor.check(leaf(&self.destination)?, self.root)?;
        #[cfg(feature = "cas-test-hooks")]
        super::fail_at("published")?;
        self.clear(tracking)
    }

    fn verify_children(&self, tree: &Snapshot, complete: bool) -> Result<(), Error> {
        if complete && self.children.len() != tree.entries.len() {
            return Err(Error::SkillConflict);
        }
        for (key, id) in &tree.entries {
            let (original, hash) = self.children.get(key).ok_or(Error::SkillConflict)?;
            if original != id || (hash.is_some() && fingerprint(tree.tree[key].as_deref()) != *hash)
            {
                return Err(Error::SkillConflict);
            }
        }
        Ok(())
    }

    pub(super) fn cleanup(&mut self, tracking: &mut Tracking<'_, '_>) -> Result<(), Error> {
        let path = self.path()?;
        let anchor = Dir::parent(&path)?;
        let name = leaf(&path)?;
        if !present(&path)? {
            // Rename never happened, already published, or unlink succeeded.
            // The caller separately verifies the pending public endpoint.
            if self.phase == Phase::Publishing {
                anchor.check(leaf(&self.destination)?, self.root)?;
            }
            return self.clear(tracking);
        }
        anchor.check(name, self.root)?;
        let tree = if self.root.kind == Kind::Directory {
            let tree = snapshot(&path)?;
            self.verify_children(&tree, self.phase == Phase::Isolating)?;
            writable(&path, &tree)?;
            Some(tree)
        } else {
            if self.root.kind == Kind::File
                && fingerprint(Some(&anchor.read(name, self.root)?)) != self.file_hash
            {
                return Err(Error::SkillConflict);
            }
            None
        };
        // From this point only a subset of the original entries may remain.
        // Never put a partial directory back at the public path.
        if self.phase != Phase::Cleaning {
            self.phase = Phase::Cleaning;
            self.record(tracking)?;
        }
        if let Some(tree) = tree {
            for (key, bytes) in tree.tree.into_iter().rev() {
                anchor.check(name, self.root)?;
                let file = native(&path, &key);
                let parent = Dir::parent(&file)?;
                let item = tree.entries[&key];
                let child = leaf(&file)?;
                if let Some(expected) = bytes {
                    if parent.read(child, item)? != expected {
                        return Err(Error::SkillConflict);
                    }
                }
                parent.unlink(child, item)?;
                #[cfg(feature = "cas-test-hooks")]
                super::fail_at("deleted")?;
            }
        }
        anchor.unlink(name, self.root)?;
        self.clear(tracking)
    }
}

pub(super) fn isolate(
    path: &Path,
    root: Entry,
    tree: Option<&Snapshot>,
    file: Option<&[u8]>,
    mut tracking: Tracking<'_, '_>,
) -> Result<(), Error> {
    let anchor = Dir::parent(path)?;
    let name = leaf(path)?;
    let temp = path.with_file_name(sibling()?);
    let mut item = Artifact::new(path, &temp, root)?;
    item.phase = Phase::Isolating;
    if let Some(tree) = tree {
        writable(path, tree)?;
        for (key, id) in &tree.entries {
            item.children
                .insert(key.clone(), (*id, fingerprint(tree.tree[key].as_deref())));
        }
        item.verify_children(&snapshot(path)?, true)?;
    }
    item.file_hash = fingerprint(file);
    anchor.check(name, root)?;
    item.record(&mut tracking)?;
    anchor.check(name, root)?;
    anchor.rename(name, leaf(&temp)?)?;
    #[cfg(feature = "cas-test-hooks")]
    super::fail_at("isolated")?;
    item.cleanup(&mut tracking)
}

pub fn resume(store: &mut Store<'_>, expected: &Path) -> Result<(), Error> {
    if let Some(mut work) = store.ledger.skill_artifact.clone() {
        if expected != work.destination {
            return Err(Error::InvalidState);
        }
        work.cleanup(&mut Some(store))?;
    }
    Ok(())
}
