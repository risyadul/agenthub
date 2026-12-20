use super::*;
use crate::{permissions::assert_private_file, HostEnv};
use std::fs;
use std::{thread, time::SystemTime};

#[test]
fn new_and_rewritten_files_are_private() {
    let dir = crate::private_tempdir();
    let paths = HostPaths::resolve(&HostEnv::isolated(dir.path())).unwrap();
    let path = dir.path().join("mcp.json");
    let writer = CasFileWriter::default();
    writer
        .update(&path, |old| {
            assert!(old.is_none());
            Ok(vec![])
        })
        .unwrap();
    assert_private_file(&path).unwrap();
    writer
        .update(&path, |old| {
            assert_eq!(old, Some([].as_slice()));
            Ok(b"{}".to_vec())
        })
        .unwrap();
    assert_private_file(&path).unwrap();
    assert_eq!(fs::read(path).unwrap(), b"{}");
    CasFileWriter::update_data(&paths, Path::new("state.json"), |_| Ok(vec![])).unwrap();
    assert_private_file(&paths.data_dir().join("state.json")).unwrap();
    assert!(CasFileWriter::update_data(&paths, Path::new("../bad"), |_| Ok(vec![])).is_err());
}

#[test]
fn enforce_before_patch_and_after_rename() {
    let dir = crate::private_tempdir();
    let path = dir.path().join("mcp.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(&path, "example").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    }
    #[cfg(windows)]
    platform::create_inherited_fixture(&path).unwrap();
    assert!(assert_private_file(&path).is_err());
    CasFileWriter::preflight_plaintext(&path.canonicalize().unwrap()).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"example");
    BEFORE_RESTRICTED_WRITE.set(Some(|target, temp| {
        assert_eq!(temp.metadata().unwrap().len(), 0);
        for file in [target, temp] {
            platform::verify_private(file).unwrap();
            #[cfg(windows)]
            {
                let access = platform::Access::snapshot(file).unwrap();
                assert!(access.protected() && !access.has_inherited_ace());
            }
        }
    }));
    CasFileWriter::new(PermissionMode::EnforceRestricted)
        .update(&path, |_| {
            assert_private_file(&path)?;
            Ok(b"synthetic".to_vec())
        })
        .unwrap();
    assert!(BEFORE_RESTRICTED_WRITE.take().is_none());
    assert_private_file(&path).unwrap();
}

#[cfg(unix)]
#[test]
fn preserves_metadata_and_links_and_rejects_dangling_link() {
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
    let dir = crate::private_tempdir();
    let target = dir.path().join("mcp.json");
    let link = dir.path().join("alias.json");
    symlink(&target, &link).unwrap();
    let writer = CasFileWriter::default();
    assert!(writer.update(&link, |_| Ok(vec![])).is_err());
    fs::write(&target, "old").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
    xattr::set(&target, "user.agenthub", b"test").unwrap();
    writer.update(&link, |_| Ok(b"updated".to_vec())).unwrap();
    assert_eq!(fs::read_link(&link).unwrap(), target);
    assert_eq!(fs::read(&target).unwrap(), b"updated");
    assert_eq!(fs::metadata(&target).unwrap().mode() & 0o7777, 0o640);
    assert_eq!(
        xattr::get(&target, "user.agenthub").unwrap().unwrap(),
        b"test"
    );
    let other = dir.path().join("other");
    fs::write(&other, "untouched").unwrap();
    let result = writer.update(&link, |_| {
        fs::remove_file(&link)?;
        symlink(&other, &link)?;
        Ok(vec![])
    });
    assert!(matches!(result, Err(Error::PathChanged)));
    assert_eq!(fs::read(other).unwrap(), b"untouched");
}

#[test]
fn rebases_patch_on_concurrent_writes_and_bounds_retries() {
    let dir = crate::private_tempdir();
    let path = dir.path().join("mcp.json");
    fs::write(&path, "base").unwrap();
    let writer = CasFileWriter::default();
    let mut attempts = 0;
    writer
        .update(&path, |old| {
            attempts += 1;
            if attempts == 1 {
                thread::scope(|s| s.spawn(|| fs::write(&path, "external")).join().unwrap())?;
            }
            let mut out = old.unwrap().to_vec();
            out.extend(b"+patch");
            Ok(out)
        })
        .unwrap();
    assert_eq!(attempts, 2);
    assert_eq!(fs::read(&path).unwrap(), b"external+patch");
    let mut attempts = 0;
    let result = writer.update(&path, |_| {
        attempts += 1;
        fs::write(&path, [attempts])?;
        Ok(vec![])
    });
    assert!(matches!(result, Err(Error::ConcurrentWrite)));
    assert_eq!(attempts, 4);
    assert_eq!(fs::read(path).unwrap(), [4]);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn post_apply_reread_detects_overwrite() {
    let dir = crate::private_tempdir();
    let path = dir.path().canonicalize().unwrap().join("mcp.json");
    let result = CasFileWriter::default().apply(
        || Ok(path.clone()),
        None,
        |_| Ok(Some(b"patch".to_vec())),
        || fs::write(&path, b"overwrite").unwrap(),
    );
    assert!(matches!(result, Err(Error::VerificationFailed)));
}

#[test]
fn sweep_keeps_live_recent_files_and_ignores_links() {
    let dir = crate::private_tempdir();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--list")
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let dead_pid = child.id();
    assert!(child.wait().unwrap().success());
    drop(child);
    let live = std::process::id();
    let make = |pid, suffix| dir.path().join(format!("{PREFIX}{pid}-{suffix}"));
    let stale = make(dead_pid, "000000000000dead");
    let recent = make(live, "0000000000000001");
    let old = make(live, "0000000000000002");
    fs::write(&recent, "").unwrap();
    fs::write(&stale, "").unwrap();
    File::create(&old)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(3660))
        .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&recent, make(dead_pid, "0000000000000003")).unwrap();
    assert_eq!(sweep_stale(&dir.path().canonicalize().unwrap()).unwrap(), 2);
    assert!(recent.exists());
    assert!(!old.exists() && !stale.exists());
    #[cfg(unix)]
    assert!(make(dead_pid, "0000000000000003").is_symlink());
}

#[cfg(target_os = "macos")]
#[test]
fn preserve_extended_acl_but_refuse_plaintext_under_it() {
    let dir = crate::private_tempdir();
    let path = dir.path().join("config");
    fs::write(&path, "old").unwrap();
    assert!(std::process::Command::new("/bin/chmod")
        .args(["+a", "everyone allow read"])
        .arg(&path)
        .status()
        .unwrap()
        .success());
    CasFileWriter::default()
        .update(&path, |_| Ok(b"ordinary".to_vec()))
        .unwrap();
    let result = CasFileWriter::new(PermissionMode::EnforceRestricted)
        .update(&path, |_| panic!("plaintext must not be requested"));
    assert!(matches!(result, Err(Error::InsecurePermissions)));
    assert_eq!(fs::read(&path).unwrap(), b"ordinary");
}

#[cfg(unix)]
#[test]
fn same_content_replacement_retries_with_new_mode() {
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::private_tempdir();
    let path = dir.path().join("config");
    fs::write(&path, "old").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let mut first = true;
    CasFileWriter::default()
        .update(&path, |_| {
            if first {
                first = false;
                let replacement = dir.path().join("other");
                fs::write(&replacement, "old")?;
                fs::set_permissions(&replacement, fs::Permissions::from_mode(0o600))?;
                fs::rename(replacement, &path)?;
            }
            Ok(b"patch".to_vec())
        })
        .unwrap();
    assert_private_file(&path).unwrap();
}

#[test]
fn r1_block_003_lock_is_reserved() {
    use crate::fs::ProcessLock;
    let dir = crate::private_tempdir();
    let paths = HostPaths::resolve(&HostEnv::isolated(dir.path())).unwrap();
    let guard = ProcessLock::lock(&paths).unwrap();
    let lock = paths.data_dir().join("process.lock");
    let original = platform::open_target(&lock, false).unwrap();
    let check = |name: &str| {
        let mut calls = 0;
        let result = CasFileWriter::update_data(&paths, Path::new(name), |_| {
            calls += 1;
            Ok(vec![1])
        });
        assert_eq!(calls, 0);
        assert!(result.is_err());
        assert_eq!(original.metadata().unwrap().len(), 0);
        assert_eq!(
            platform::file_identity(&original).unwrap(),
            platform::file_identity(&platform::open_target(&lock, false).unwrap()).unwrap()
        );
        assert!(matches!(
            ProcessLock::try_lock(&paths),
            Err(Error::LockBusy)
        ));
    };
    check("process.lock");
    check("PROCESS.LOCK");
    {
        let state = paths.data_dir().join("state.json");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&lock, &state).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(&lock, &state).unwrap();
        check("state.json");
        // read_link may omit the Windows verbatim prefix. Require the link
        // itself to survive and compare its resolved target in canonical form.
        let link = fs::read_link(&state).unwrap();
        assert_eq!(
            fs::canonicalize(state.parent().unwrap().join(link)).unwrap(),
            fs::canonicalize(&lock).unwrap()
        );
        fs::remove_file(&state).unwrap();
    }
    #[cfg(unix)]
    {
        let state = paths.data_dir().join("state.json");
        fs::hard_link(&lock, &state).unwrap();
        assert!(CasFileWriter::update_data(&paths, Path::new("state.json"), |_| panic!()).is_err());
        fs::remove_file(&state).unwrap();
    }
    drop(guard);
    ProcessLock::try_lock(&paths).unwrap();
}

thread_local! {
    static HOOK:std::cell::RefCell<Option<Box<dyn FnOnce()+Send>>>=const{std::cell::RefCell::new(None)};
}
pub(super) fn during_hash() {
    if let Some(action) = HOOK.take() {
        thread::spawn(action).join().unwrap();
    }
}
fn on_hash(action: impl FnOnce() + Send + 'static) {
    HOOK.set(Some(Box::new(action)));
}

#[test]
fn r1_block_004_concurrent_save_during_final_hash() {
    let dir = crate::private_tempdir();
    for exists in [true, false] {
        for i in 0..8 {
            let file = dir.path().join(format!("{exists}-{i}"));
            if exists {
                fs::write(&file, "old").unwrap();
            }
            let dest = file.clone();
            on_hash(move || {
                let saved = dest.with_extension("save");
                fs::write(&saved, "new").unwrap();
                fs::rename(saved, dest).unwrap();
            });
            let mut calls = 0;
            CasFileWriter::default()
                .update(&file, |old| {
                    calls += 1;
                    let mut bytes = old.unwrap_or_default().to_vec();
                    bytes.push(b'!');
                    Ok(bytes)
                })
                .unwrap();
            assert_eq!(fs::read(file).unwrap(), b"new!");
            assert_eq!(calls, 2);
        }
    }
}

#[cfg(unix)]
#[test]
fn r1_block_004_concurrent_link_survives() {
    let dir = crate::private_tempdir();
    let file = dir.path().join("target");
    let other = dir.path().join("other");
    fs::write(&file, "old").unwrap();
    fs::write(&other, "other").unwrap();
    let dest = file.clone();
    on_hash(move || {
        fs::remove_file(&dest).unwrap();
        std::os::unix::fs::symlink(other, dest).unwrap();
    });
    assert!(CasFileWriter::default()
        .update(&file, |_| Ok(vec![]))
        .is_err());
    assert!(file.is_symlink());
    assert_eq!(fs::read(file).unwrap(), b"other");
}

#[cfg(unix)]
#[test]
fn r1_block_005_in_place_metadata_change() {
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::private_tempdir();
    let file = dir.path().join("target");
    fs::write(&file, "old").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let dest = file.clone();
    on_hash(move || {
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o600)).unwrap();
        xattr::set(dest, "user.agenthub", b"new").unwrap();
    });
    let mut calls = 0;
    CasFileWriter::default()
        .update(&file, |_| {
            calls += 1;
            Ok(vec![])
        })
        .unwrap();
    assert_eq!(calls, 2);
    assert_private_file(&file).unwrap();
    assert_eq!(xattr::get(file, "user.agenthub").unwrap().unwrap(), b"new");
}

#[cfg(unix)]
#[test]
fn r1_block_006_sweep_refuses_ancestor_links_and_malformed_names() {
    let dir = crate::private_tempdir();
    let root = dir.path().canonicalize().unwrap();
    let real = root.join("outside/subdir");
    private_subdir(&root.join("outside"));
    private_subdir(&real);
    std::os::unix::fs::symlink(root.join("outside"), root.join("link")).unwrap();
    for suffix in ["notes", "000000000000000a", "000000000000000B"] {
        File::create(real.join(format!("{PREFIX}12-{suffix}")))
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();
    }
    assert!(sweep_stale(&root.join("link/subdir")).is_err());
    assert_eq!(fs::read_dir(&real).unwrap().count(), 3);
    assert_eq!(sweep_stale(&real).unwrap(), 1);
    assert!(real.join(".agenthub-tmp-12-notes").exists());
}

#[cfg(unix)]
fn private_subdir(path: &Path) {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path).unwrap();
}

#[cfg(unix)]
#[test]
fn r1_block_006_sweep_does_not_unlink_swapped_directory_or_entry() {
    let dir = crate::private_tempdir();
    let root = dir.path().canonicalize().unwrap();
    let live = root.join("live");
    let moved = root.join("moved");
    private_subdir(&live);
    let name = ".agenthub-tmp-12-0000000000000001";
    let path = live.join(name);
    File::create(&path)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    let result = sweep(&live, || {
        fs::rename(&live, &moved).unwrap();
        private_subdir(&live);
        fs::write(&path, "other").unwrap();
    });
    assert!(matches!(result, Err(Error::PathChanged)));
    assert_eq!(fs::read(&path).unwrap(), b"other");
    let old = moved.join(name);
    let removed = sweep(&moved, || {
        fs::remove_file(&old).unwrap();
        fs::write(&old, "replaced").unwrap();
    })
    .unwrap();
    assert_eq!(removed, 0);
    assert_eq!(fs::read(old).unwrap(), b"replaced");
}

#[cfg(unix)]
#[test]
fn r1_block_004_cleanup_is_relative_and_identity_checked() {
    for swap_directory in [true, false] {
        let dir = crate::private_tempdir();
        let root = dir.path().canonicalize().unwrap();
        let live = root.join("live");
        private_subdir(&live);
        let path = live.join("target");
        fs::write(&path, "old").unwrap();
        let parent = live.clone();
        let moved = root.join("moved");
        let saved = moved.clone();
        on_hash(move || {
            let name = fs::read_dir(&parent)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .find(|s| writer_pid(s).is_some())
                .unwrap();
            if swap_directory {
                fs::rename(&parent, &saved).unwrap();
                private_subdir(&parent);
            } else {
                fs::remove_file(parent.join(&name)).unwrap();
            }
            fs::write(parent.join(name), "unrelated").unwrap();
        });
        assert!(CasFileWriter::default()
            .update(&path, |_| Ok(vec![]))
            .is_err());
        let unrelated = fs::read_dir(&live)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| writer_pid(p.file_name().unwrap()).is_some())
            .unwrap();
        assert_eq!(fs::read(unrelated).unwrap(), b"unrelated");
        if swap_directory {
            assert_eq!(fs::read_dir(moved).unwrap().count(), 1);
        }
    }
}

#[cfg(unix)]
#[test]
fn r1_block_004_refuses_replaceable_parent() {
    use std::os::unix::fs::PermissionsExt;
    let temp = crate::private_tempdir();
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o777)).unwrap();
    assert!(matches!(
        CasFileWriter::default().update(&temp.path().join("target"), |_| panic!()),
        Err(Error::InsecurePermissions)
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn r1_block_005_acl_only_change_rebases() {
    let dir = crate::private_tempdir();
    let file = dir.path().join("target");
    fs::write(&file, "old").unwrap();
    platform::restrict(&File::open(&file).unwrap()).unwrap();
    let dest = file.clone();
    on_hash(move || {
        assert!(std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone deny execute"])
            .arg(dest)
            .status()
            .unwrap()
            .success());
    });
    let mut calls = 0;
    CasFileWriter::default()
        .update(&file, |_| {
            calls += 1;
            Ok(vec![])
        })
        .unwrap();
    assert_eq!(calls, 2);
    assert!(platform::verify_private(&File::open(file).unwrap()).is_err());
}

#[cfg(windows)]
#[test]
fn windows_preserves_dacl_and_restricts_plaintext() {
    let dir = crate::private_tempdir();
    let path = dir.path().join("target");
    platform::create_inherited_fixture(&path).unwrap();
    let snapshot = || platform::Access::snapshot(&File::open(&path).unwrap()).unwrap();
    let inherited = snapshot();
    assert!(!inherited.protected());
    assert!(inherited.has_inherited_ace());
    CasFileWriter::default()
        .update(&path, |_| Ok(b"ordinary".to_vec()))
        .unwrap();
    assert!(snapshot() == inherited, "inherited owner or DACL changed");

    let mut before_write = None;
    CasFileWriter::new(PermissionMode::EnforceRestricted)
        .update(&path, |_| {
            assert_private_file(&path)?;
            before_write = Some(snapshot());
            Ok(b"synthetic".to_vec())
        })
        .unwrap();
    assert_private_file(&path).unwrap();
    let protected = before_write.unwrap();
    assert!(protected.protected());
    assert!(!protected.has_inherited_ace());
    assert!(snapshot() == protected, "restricted owner or DACL changed");
    CasFileWriter::default()
        .update(&path, |_| Ok(b"ordinary".to_vec()))
        .unwrap();
    assert_private_file(&path).unwrap();
    assert!(snapshot() == protected, "protected owner or DACL changed");
}

#[cfg(windows)]
#[test]
fn windows_preserves_default_owner_and_legacy_dacl() {
    let dir = crate::private_tempdir();
    let path = dir.path().join("target");
    // Elevated runners may assign the Administrators group as default owner.
    fs::write(&path, "old").unwrap();
    let original = platform::Access::snapshot(&File::open(&path).unwrap()).unwrap();
    CasFileWriter::default()
        .update(&path, |_| Ok(b"new".to_vec()))
        .unwrap();
    assert!(original.still_matches(&File::open(&path).unwrap()).unwrap());
    assert_eq!(fs::read(&path).unwrap(), b"new");
}

#[cfg(windows)]
#[test]
fn windows_harness_link_is_preserved() {
    let dir = crate::private_tempdir();
    let target = dir.path().join("config");
    let link = dir.path().join("alias");
    fs::write(&target, b"base").unwrap();
    std::os::windows::fs::symlink_file(&target, &link).unwrap();
    CasFileWriter::default()
        .update(&link, |_| Ok(b"new".to_vec()))
        .unwrap();
    assert!(link.is_symlink());
    assert_eq!(fs::read(target).unwrap(), b"new");
}

#[cfg(unix)]
#[test]
fn r2_block_003_harness_alias_cannot_replace_process_lock() {
    use crate::fs::ProcessLock;
    let dir = crate::private_tempdir();
    let paths = HostPaths::resolve(&HostEnv::isolated(dir.path())).unwrap();
    let held = ProcessLock::lock(&paths).unwrap();
    let lock = paths.data_dir().join("process.lock");
    let original = File::open(&lock).unwrap();
    let alias = dir.path().join("mcp.json");
    std::os::unix::fs::symlink(&lock, &alias).unwrap();
    let mut calls = 0;
    let result = CasFileWriter::default().update(&alias, |_| {
        calls += 1;
        Ok(b"canary".to_vec())
    });
    let unchanged = platform::file_identity(&original).unwrap()
        == platform::file_identity(&File::open(&lock).unwrap()).unwrap();
    let busy = matches!(ProcessLock::try_lock(&paths), Err(Error::LockBusy));
    assert_eq!(
        (
            result.is_err(),
            calls,
            unchanged,
            fs::metadata(&lock).unwrap().len(),
            busy
        ),
        (true, 0, true, 0, true)
    );
    assert_eq!(fs::read_link(&alias).unwrap(), lock);
    // Exercise the identity guard with no reserved spelling in the path.
    let other = dir.path().join("other.json");
    fs::hard_link(&lock, &other).unwrap();
    assert!(matches!(
        CasFileWriter::default().update(&other, |_| panic!("lock alias reached callback")),
        Err(Error::InvalidDestination)
    ));
    fs::remove_file(other).unwrap();
    assert!(matches!(
        ProcessLock::try_lock(&paths),
        Err(Error::LockBusy)
    ));
    drop(held);
    ProcessLock::try_lock(&paths).unwrap();
}

#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
struct Observation {
    discarded: bool,
    mode: u32,
    contains_canary: bool,
}

#[cfg(unix)]
thread_local! {
    static BEFORE_READ:std::cell::RefCell<Option<Box<dyn FnOnce()+Send>>>=const{std::cell::RefCell::new(None)};
    static OBSERVATIONS:std::cell::RefCell<Option<Vec<Observation>>>=const{std::cell::RefCell::new(None)};
    pub(super) static FAIL_METADATA_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

thread_local! {
    static DURING_METADATA_SYNC: std::cell::RefCell<Option<Box<dyn FnOnce() + Send>>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn during_metadata_sync() {
    if let Some(action) = DURING_METADATA_SYNC.take() {
        thread::spawn(action).join().unwrap();
    }
}

#[cfg(unix)]
pub(super) fn before_read() {
    if let Some(action) = BEFORE_READ.take() {
        thread::spawn(action).join().unwrap();
    }
}

#[cfg(unix)]
pub(super) fn inspect_sibling(temp: &Temp<'_>, discarded: bool) {
    use std::os::unix::fs::MetadataExt;
    OBSERVATIONS.with_borrow_mut(|log| {
        if let Some(log) = log {
            let file = temp.parent.target(temp.name, false).unwrap();
            log.push(Observation {
                discarded,
                mode: file.metadata().unwrap().mode() & 0o7777,
                contains_canary: read(&file).unwrap().starts_with(b"private-canary"),
            });
        }
    });
}

#[cfg(unix)]
#[test]
fn r2_block_005_tightening_before_read_never_exposes_private_bytes() {
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::private_tempdir();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
    let path = dir.path().join("target");
    fs::write(&path, "public").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let target = path.clone();
    BEFORE_READ.set(Some(Box::new(move || {
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(target, "private-canary").unwrap();
    })));
    // Force a discarded sibling too, even if the first stale snapshot was
    // detected before the patch callback and before creating any sibling.
    let target = path.clone();
    on_hash(move || fs::write(target, "private-canary-new").unwrap());
    OBSERVATIONS.set(Some(Vec::new()));
    CasFileWriter::default()
        .update(&path, |input| {
            let mut output = input.unwrap().to_vec();
            output.extend(b"-patched");
            Ok(output)
        })
        .unwrap();
    let observed = OBSERVATIONS.take().unwrap();
    assert_eq!(
        observed,
        [
            Observation {
                discarded: true,
                mode: 0o600,
                contains_canary: true
            },
            Observation {
                discarded: false,
                mode: 0o600,
                contains_canary: true
            }
        ]
    );
    assert_eq!(fs::read(&path).unwrap(), b"private-canary-new-patched");
    assert_private_file(&path).unwrap();
}

#[cfg(unix)]
#[test]
fn r2_block_005_private_sibling_through_hash() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = crate::private_tempdir();
    let path = dir.path().join("target");
    fs::write(&path, "example").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let parent = dir.path().to_owned();
    on_hash(move || {
        let temp = fs::read_dir(parent)
            .unwrap()
            .map(Result::unwrap)
            .find(|e| writer_pid(&e.file_name()).is_some())
            .unwrap();
        assert_private_file(&temp.path()).unwrap();
    });
    CasFileWriter::default()
        .update(&path, |_| Ok(b"updated".to_vec()))
        .unwrap();
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o7777, 0o644);
}

#[cfg(unix)]
#[test]
fn r2_block_005_access_change_before_read_skips_stale_callback() {
    let dir = crate::private_tempdir();
    let path = dir.path().join("target");
    fs::write(&path, b"base").unwrap();
    let target = path.clone();
    BEFORE_READ.set(Some(Box::new(move || {
        xattr::set(target, "user.agenthub", b"changed").unwrap();
    })));
    let mut calls = 0;
    CasFileWriter::default()
        .update(&path, |_| {
            calls += 1;
            Ok(b"updated".to_vec())
        })
        .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(
        xattr::get(path, "user.agenthub").unwrap().unwrap(),
        b"changed"
    );
}

#[cfg(unix)]
#[test]
fn r3_warn_002_metadata_sync_failure_discards_edit() {
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::private_tempdir();
    let path = dir.path().join("target");
    fs::write(&path, "original").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let original = File::open(&path).unwrap();
    let mut calls = 0;
    OBSERVATIONS.set(Some(Vec::new()));
    FAIL_METADATA_SYNC.set(true);
    let result = CasFileWriter::default().update(&path, |_| {
        calls += 1;
        Ok(b"updated".to_vec())
    });
    let observed = OBSERVATIONS.take().unwrap();
    assert!(matches!(result, Err(Error::Io(e)) if e.raw_os_error() == Some(libc::EIO)));
    assert_eq!(calls, 1);
    assert_eq!(observed.len(), 1);
    assert!(observed[0].discarded);
    assert_eq!(observed[0].mode, 0o640);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert_eq!(
        platform::file_identity(&original).unwrap(),
        platform::file_identity(&File::open(&path).unwrap()).unwrap()
    );
}

#[cfg(unix)]
#[test]
fn r4_block_010_rebases_in_place_save_during_metadata_sync() {
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::private_tempdir();
    let path = dir.path().join("target");
    fs::write(&path, "old").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    xattr::set(&path, "user.agenthub", b"preserved").unwrap();
    let access = platform::Access::snapshot(&File::open(&path).unwrap()).unwrap();

    // Overwrite the same three bytes without truncating or replacing the inode.
    let mut harness = File::options().write(true).open(&path).unwrap();
    DURING_METADATA_SYNC.set(Some(Box::new(move || harness.write_all(b"new").unwrap())));
    let mut calls = 0;
    CasFileWriter::default()
        .update(&path, |input| {
            calls += 1;
            let mut output = input.unwrap().to_vec();
            output.push(b'!');
            Ok(output)
        })
        .unwrap();

    assert_eq!(
        (calls, fs::read_to_string(&path).unwrap()),
        (2, "new!".to_owned())
    );
    assert!(access.still_matches(&File::open(&path).unwrap()).unwrap());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn windows_direct_replacements_refuse_named_streams_before_mutation() {
    for (mode, runtime) in [
        (PermissionMode::PreserveExisting, false),
        (PermissionMode::EnforceRestricted, false),
        (PermissionMode::EnforceRestricted, true),
    ] {
        let dir = crate::private_tempdir();
        let paths = HostPaths::resolve(&HostEnv::isolated(dir.path())).unwrap();
        let parent = if runtime {
            paths.create_data_dir().unwrap();
            paths.data_dir()
        } else {
            dir.path()
        };
        let path = parent.join("target");
        platform::create_inherited_fixture(&path).unwrap();
        let stream = parent.join("target:extra");
        fs::write(&stream, "keep").unwrap();
        let original = File::open(&path).unwrap();
        let descriptor = platform::security_descriptor(&original).unwrap();
        let mut calls = 0;
        let patch = |_: Option<&[u8]>| {
            calls += 1;
            Ok(b"new".to_vec())
        };
        let result = if runtime {
            CasFileWriter::update_data(&paths, Path::new("target"), patch)
        } else {
            CasFileWriter::new(mode).update(&path, patch)
        };
        assert!(matches!(result, Err(Error::InsecurePermissions)));
        assert_eq!(calls, 0);
        let live = File::open(&path).unwrap();
        assert_eq!(
            platform::file_identity(&original).unwrap(),
            platform::file_identity(&live).unwrap()
        );
        assert!(platform::security_descriptor(&live).unwrap() == descriptor);
        assert_eq!(fs::read(&path).unwrap(), b"example");
        assert_eq!(fs::read(stream).unwrap(), b"keep");
        assert_eq!(fs::read_dir(parent).unwrap().count(), 1);
    }
}

#[cfg(windows)]
#[test]
fn windows_restricted_rechecks_streams_before_install() {
    let dir = crate::private_tempdir();
    let path = dir.path().join("target");
    platform::create_inherited_fixture(&path).unwrap();
    let original = File::open(&path).unwrap();
    let stream = dir.path().join("target:extra");
    let late = stream.clone();
    on_hash(move || fs::write(late, "keep").unwrap());
    let result = CasFileWriter::new(PermissionMode::EnforceRestricted)
        .update(&path, |_| Ok(b"new".to_vec()));
    assert!(matches!(result, Err(Error::InsecurePermissions)));
    assert_eq!(
        platform::file_identity(&original).unwrap(),
        platform::file_identity(&File::open(&path).unwrap()).unwrap()
    );
    assert_eq!(fs::read(&path).unwrap(), b"example");
    assert_eq!(fs::read(stream).unwrap(), b"keep");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn windows_cleanup_survives_staged_dacl_without_delete() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_ALL_ACCESS, FILE_DELETE_CHILD};
    let dir = crate::private_tempdir();
    let paths = HostPaths::resolve(&HostEnv::isolated(dir.path())).unwrap();
    paths.create_data_dir().unwrap();
    let parent = paths.data_dir();
    let path = parent.join("target");
    CasFileWriter::default()
        .update(&path, |_| Ok(b"old".to_vec()))
        .unwrap();
    platform::set_fixture_access(parent, FILE_ALL_ACCESS & !FILE_DELETE_CHILD).unwrap();
    platform::set_fixture_access(&path, FILE_ALL_ACCESS & !DELETE).unwrap();
    let original = File::open(&path).unwrap();
    let access = platform::Access::snapshot(&original).unwrap();
    assert!(access.direct_rename());
    assert_eq!(
        File::options()
            .access_mode(DELETE)
            .open(&path)
            .unwrap_err()
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    let target = path.clone();
    DURING_METADATA_SYNC.set(Some(Box::new(move || {
        let sibling = fs::read_dir(target.parent().unwrap())
            .unwrap()
            .map(Result::unwrap)
            .find(|e| writer_pid(&e.file_name()).is_some())
            .unwrap();
        assert!(access
            .still_matches(&File::open(sibling.path()).unwrap())
            .unwrap());
        fs::write(target, "new").unwrap();
    })));
    let mut calls = 0;
    let result = CasFileWriter::default().update(&path, |input| {
        calls += 1;
        if calls == 2 {
            assert_eq!(input.unwrap(), b"new");
            assert_eq!(fs::read_dir(parent).unwrap().count(), 1);
        }
        Ok(b"patched".to_vec())
    });
    // First attempt conflicts, then the live target denies replacement.
    assert_eq!(calls, 2);
    // A denied direct rename leaves the target untouched. The session
    // must be able to discard its intent instead of asking for recovery.
    assert!(matches!(result, Err(Error::Io(_))));
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read_dir(parent).unwrap().count(), 1);
    platform::set_fixture_access(&path, FILE_ALL_ACCESS).unwrap();
    platform::set_fixture_access(parent, FILE_ALL_ACCESS).unwrap();
}

#[test]
fn check_revalidates_after_a_missing_entry_appears_without_rewriting_it() {
    let dir = crate::private_tempdir();
    let path = dir.path().canonicalize().unwrap().join("fixture.json");
    CasFileWriter::check(&path, |raw| {
        assert!(raw.is_none());
        Ok(())
    })
    .unwrap();
    assert!(!path.exists());
    let result = CasFileWriter::check(&path, |raw| {
        if raw.is_some() {
            return Err(Error::ConcurrentWrite);
        }
        fs::write(&path, b"external")?;
        Ok(())
    });
    assert!(matches!(result, Err(Error::ConcurrentWrite)));
    assert_eq!(fs::read(&path).unwrap(), b"external");
}
