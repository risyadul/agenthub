//! v2 frames paths and bytes separately so neither separator characters nor
//! empty directories can introduce ambiguous concatenations.
use super::pinned::{Dir, Entry, Kind};
use crate::Error;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub(crate) type Tree = BTreeMap<String, Option<Vec<u8>>>;

#[derive(Default, PartialEq)]
pub(super) struct Snapshot {
    pub tree: Tree,
    pub entries: BTreeMap<String, Entry>,
}
pub(crate) fn read(root: &Path) -> Result<Tree, Error> {
    Ok(snapshot(root)?.tree)
}
pub(super) fn snapshot(root: &Path) -> Result<Snapshot, Error> {
    snapshot_bounded(root, u64::MAX)
}
pub(crate) fn import_tree(root: &Path) -> Result<Tree, Error> {
    Ok(snapshot_bounded(root, 32 * 1024 * 1024)?.tree)
}
fn snapshot_bounded(root: &Path, mut budget: u64) -> Result<Snapshot, Error> {
    fn visit(
        dir: &Path,
        prefix: &str,
        snapshot: &mut Snapshot,
        budget: &mut u64,
    ) -> Result<(), Error> {
        if prefix.len() > 4096 || dir.components().count() > 256 {
            return Err(Error::InvalidSkill);
        }
        let parent = Dir::new(dir)?;
        for leaf in parent.names()? {
            let name = leaf.to_str().ok_or(Error::InvalidSkill)?;
            if name.contains(['\\', '/', ':', '\0'])
                || name.ends_with(['.', ' '])
                || name == "."
                || name == ".."
            {
                return Err(Error::InvalidSkill);
            }
            let key = format!("{prefix}{name}");
            let path = dir.join(name);
            let entry = parent.entry(&leaf)?;
            if *budget != u64::MAX {
                *budget = budget
                    .checked_sub(key.len() as u64 + 256)
                    .ok_or(Error::InvalidSkill)?;
            }
            snapshot.entries.insert(key.clone(), entry);
            match entry.kind {
                Kind::Directory => {
                    snapshot.tree.insert(key.clone(), None);
                    visit(&path, &format!("{key}/"), snapshot, budget)?;
                    parent.check(&leaf, entry)?;
                }
                Kind::File => {
                    #[cfg(all(test, unix))]
                    super::swaps::hit("read", &path);
                    let bytes = parent.read_bounded(&leaf, entry, *budget)?;
                    if *budget != u64::MAX {
                        *budget -= bytes.len() as u64;
                    }
                    snapshot.tree.insert(key, Some(bytes));
                }
                Kind::Link => return Err(Error::InvalidSkill),
            }
        }
        parent.verify()
    }
    let mut tree = Snapshot::default();
    visit(root, "", &mut tree, &mut budget)?;
    Ok(tree)
}

pub(crate) fn digest(tree: &Tree) -> String {
    fn frame(h: &mut Sha256, data: &[u8]) {
        h.update((data.len() as u64).to_be_bytes());
        h.update(data);
    }
    let mut hash = Sha256::new();
    hash.update(b"agenthub-skill-v2\0");
    for (path, bytes) in tree {
        frame(&mut hash, path.as_bytes());
        hash.update([u8::from(bytes.is_some())]);
        if let Some(bytes) = bytes {
            match std::str::from_utf8(bytes) {
                Ok(text) if !bytes.contains(&0) => {
                    frame(&mut hash, text.replace("\r\n", "\n").as_bytes())
                }
                _ => frame(&mut hash, bytes),
            }
        }
    }
    format!("v2:{:x}", hash.finalize())
}

pub fn tree_hash(path: &Path) -> Result<String, Error> {
    Ok(digest(&read(
        &fs::canonicalize(path.parent().ok_or(Error::InvalidSkill)?)?
            .join(path.file_name().ok_or(Error::InvalidSkill)?),
    )?))
}

pub(crate) fn native(root: &Path, key: &str) -> PathBuf {
    key.split('/').fold(root.to_owned(), |p, part| p.join(part))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn v2_lf_crlf_binary_and_entry_kinds() {
        let temp = tempfile::tempdir().unwrap();
        let p = temp.path();
        fs::write(p.join("a"), "é\r\nhello\r\n").unwrap();
        let first = tree_hash(p).unwrap();
        fs::write(p.join("a"), "é\nhello\n").unwrap();
        assert_eq!(first, tree_hash(p).unwrap());
        fs::create_dir(p.join("empty")).unwrap();
        assert_ne!(first, tree_hash(p).unwrap());
        for binary in [0, 255] {
            fs::write(p.join("a"), [binary, 13, 10]).unwrap();
            let crlf = tree_hash(p).unwrap();
            fs::write(p.join("a"), [binary, 10]).unwrap();
            assert_ne!(crlf, tree_hash(p).unwrap());
        }
    }
}
