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
    fs::write(&path, "example").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    }
    assert!(assert_private_file(&path).is_err());
    CasFileWriter::new(PermissionMode::EnforceRestricted)
        .update(&path, |_| {
            assert_private_file(&path)?;
            Ok(b"synthetic".to_vec())
        })
        .unwrap();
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
        |_| Ok(b"patch".to_vec()),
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
        assert_eq!(fs::read_link(&state).unwrap(), lock);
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
    fs::write(&path, "old").unwrap();
    // The self-relative descriptor includes both the owner and DACL.
    let descriptor = || platform::security_descriptor(&File::open(&path).unwrap()).unwrap();
    let initial = descriptor();
    CasFileWriter::default()
        .update(&path, |_| Ok(b"ordinary".to_vec()))
        .unwrap();
    assert_eq!(descriptor(), initial);
    let mut before_write = None;
    CasFileWriter::new(PermissionMode::EnforceRestricted)
        .update(&path, |_| {
            assert_private_file(&path)?;
            before_write = Some(descriptor());
            Ok(b"synthetic".to_vec())
        })
        .unwrap();
    assert_private_file(&path).unwrap();
    assert_ne!(descriptor(), initial);
    assert_eq!(descriptor(), before_write.unwrap());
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
