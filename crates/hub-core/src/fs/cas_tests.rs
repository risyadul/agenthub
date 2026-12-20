use super::*;
use crate::{permissions::assert_private_file, HostEnv};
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
    let path = dir.path().join("mcp.json");
    let result = CasFileWriter::default().apply(
        || Ok(path.clone()),
        |_| Ok(()),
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
    let stale = make(dead_pid, "dead");
    let recent = make(live, "recent");
    let old = make(live, "old");
    fs::write(&recent, "").unwrap();
    fs::write(&stale, "").unwrap();
    File::create(&old)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(3660))
        .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&recent, make(dead_pid, "link")).unwrap();
    assert_eq!(sweep_stale(dir.path()).unwrap(), 2);
    assert!(recent.exists());
    assert!(!old.exists() && !stale.exists());
    #[cfg(unix)]
    assert!(make(dead_pid, "link").is_symlink());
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
