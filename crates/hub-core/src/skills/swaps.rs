use super::*;
use std::{
    cell::RefCell,
    os::unix::fs::{symlink, PermissionsExt},
    time::SystemTime,
};

type Hook = Box<dyn FnOnce(&Path)>;
thread_local! {
    static HOOK:RefCell<Option<(&'static str,Hook)>>=const{RefCell::new(None)};
}
fn arm(stage: &'static str, f: impl FnOnce(&Path) + 'static) {
    HOOK.replace(Some((stage, Box::new(f))));
}
pub(super) fn hit(stage: &str, p: &Path) -> bool {
    if HOOK.with_borrow(|h| h.as_ref().is_some_and(|(s, _)| *s == stage)) {
        (HOOK.take().unwrap().1)(p);
        true
    } else {
        false
    }
}

fn capture(p: &Path) -> (SystemTime, Vec<u8>, SystemTime) {
    let file = p.join("SKILL.md");
    (
        p.metadata().unwrap().modified().unwrap(),
        fs::read(&file).unwrap(),
        file.metadata().unwrap().modified().unwrap(),
    )
}
fn swap(stage: &'static str) {
    let tmp = crate::private_tempdir();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let source = root.join("source");
    let live = root.join("live");
    for dir in [&source, &live] {
        fs::create_dir(dir).unwrap();
        fs::write(dir.join("SKILL.md"), "original").unwrap();
    }
    let hash = tree_hash::tree_hash(&live).unwrap();
    let before = capture(&source);
    let redirect = source.clone();
    let swapped = live.clone();
    arm(stage, move |_| {
        fs::rename(&swapped, swapped.with_extension("prior")).unwrap();
        symlink(&redirect, &swapped).unwrap();
    });
    let refused = match stage {
        "read" => tree_hash::tree_hash(&live).is_err(),
        "probe" => linker::probe(&source, &live).is_err(),
        "install" => linker::copy(&source, &live.join("copy"), &hash).is_err(),
        "prune" => linker::remove_copy(&live, &hash).is_err(),
        _ => unreachable!(),
    };
    assert!(HOOK.take().is_none());
    assert_eq!(capture(&source), before);
    assert!(refused);
}
#[test]
fn r1_block_001_read() {
    swap("read")
}
#[test]
fn r1_block_001_probe() {
    swap("probe")
}
#[test]
fn r1_block_001_install() {
    swap("install")
}
#[test]
fn r1_block_001_prune() {
    swap("prune")
}

#[test]
fn r1_block_001_unlink_replacement() {
    let tmp = crate::private_tempdir();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let dst = root.join("link");
    let file = root.join("replacement");
    fs::write(&file, "unmanaged").unwrap();
    let stamp = file.metadata().unwrap().modified().unwrap();
    symlink(&root, &dst).unwrap();
    arm("unlink", move |p| fs::rename(file, p).unwrap());
    let link = linker::Link {
        source: root,
        tier: linker::Tier::Symlink,
    };
    let outcome = link.remove(&dst);
    assert_eq!(fs::read(&dst).unwrap(), b"unmanaged");
    assert_eq!(dst.metadata().unwrap().modified().unwrap(), stamp);
    assert!(outcome.is_err());
}

#[test]
fn r1_block_001_copy_leaf_replacement() {
    let tmp = crate::private_tempdir();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let dst = root.join("copy");
    fs::create_dir(&dst).unwrap();
    fs::write(dst.join("SKILL.md"), "original").unwrap();
    let hash = tree_hash::tree_hash(&dst).unwrap();
    let file = root.join("replacement");
    fs::write(&file, "unmanaged").unwrap();
    let stamp = file.metadata().unwrap().modified().unwrap();
    arm("prune", move |p| {
        fs::rename(file, p.join("SKILL.md")).unwrap()
    });
    assert!(linker::remove_copy(&dst, &hash).is_err());
    let file = dst.join("SKILL.md");
    assert_eq!(fs::read(&file).unwrap(), b"unmanaged");
    assert_eq!(file.metadata().unwrap().modified().unwrap(), stamp);
}

#[test]
fn r1_warn_004_private_before_write_and_on_failure() {
    let tmp = crate::private_tempdir();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let src = root.join("source");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("SKILL.md"), "body").unwrap();
    let hash = tree_hash::tree_hash(&src).unwrap();
    let check = |p: &Path| {
        assert_eq!(
            p.parent().unwrap().metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(p.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    };
    arm("write", move |p| {
        check(p);
        assert_eq!(p.metadata().unwrap().len(), 0);
        arm("partial", move |p| {
            check(p);
            assert_eq!(fs::read(p).unwrap(), b"bo");
        })
    });
    let dst = root.join("dest");
    assert!(linker::copy(&src, &dst, &hash).is_err());
    assert!(HOOK.take().is_none());
    let stage = fs::read_dir(&root)
        .unwrap()
        .flatten()
        .find(|e| e.path() != src)
        .unwrap();
    check(&stage.path().join("SKILL.md"));
}
