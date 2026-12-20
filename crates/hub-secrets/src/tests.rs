use super::*;
use hub_core::{permissions::assert_private_file, HostEnv, HostPaths};
use std::fs;

const KEY: &str = "secret://demo/KEY";

fn value() -> SecretValue {
    SecretValue::new("SYNTHETIC_CANARY").unwrap()
}

fn fixture() -> (tempfile::TempDir, HostPaths) {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let paths = HostPaths::resolve(&HostEnv::isolated(dir.path())).unwrap();
    (dir, paths)
}

#[test]
fn redacted_and_fail_closed() {
    assert_eq!(
        format!("{} {:?}", value(), value()),
        "<REDACTED> <REDACTED>"
    );
    let mut env = EnvSecretStore::injected(BTreeMap::from([
        ("EMPTY".into(), "".into()),
        ("KEY".into(), "test".into()),
    ]));
    for uri in ["env://EMPTY", "env://MISSING"] {
        assert!(matches!(env.get(uri), Err(Error::MissingSecret)));
    }
    assert_eq!(env.get("env://KEY").unwrap().expose(), b"test");
    assert!(env.set("env://KEY", value()).is_err());
    assert!(env.get("env://1BAD").is_err());
}

fn contract(store: &mut dyn SecretStore) {
    let backup = "secret://backup/t/claude/demo/KEY";
    let other = "secret://backup/tx/codex/demo/KEY";
    for key in [KEY, backup, other] {
        store.set(key, value()).unwrap();
        assert_eq!(store.get(key).unwrap().expose(), value().expose());
    }
    for key in [
        "env://KEY",
        "op://demo/KEY",
        "secret://backup/t/../demo/KEY",
        "secret://demo/KEY/",
    ] {
        assert!(store.set(key, value()).is_err());
    }
    store.delete_backup_prefix("t").unwrap();
    assert_eq!(store.list().unwrap(), [other, KEY]);
    store.delete(other).unwrap();
    assert_eq!(store.list().unwrap(), [KEY]);
}

#[test]
fn private_persistent_map_and_mock() {
    contract(&mut InMemoryMockStore::default());
    let (_dir, paths) = fixture();
    contract(&mut FileSecretStore::open(&paths).unwrap());
    let file = paths.data_dir().join("secrets.json");
    assert_private_file(&file).unwrap();
    let mut store = FileSecretStore::open(&paths).unwrap();
    assert_eq!(store.get(KEY).unwrap().expose(), value().expose());
    fs::write(&file, r#"{"SYNTHETIC_CANARY":"test"}"#).unwrap();
    assert!(matches!(store.list(), Err(Error::InvalidSecretStore)));
    assert!(store.set(KEY, value()).is_err());
}

#[test]
fn rejects_untrusted_existing_permissions() {
    let (_dir, paths) = fixture();
    let mut store = FileSecretStore::open(&paths).unwrap();
    let file = paths.data_dir().join("secrets.json");
    fs::write(&file, "{}").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    }
    for result in [
        store.get(KEY).map(drop),
        store.set(KEY, value()),
        store.delete(KEY),
        store.list().map(drop),
        store.delete_backup_prefix("t"),
    ] {
        assert!(matches!(result, Err(Error::InsecureSecretStorePermissions)));
    }
    assert_eq!(fs::read(&file).unwrap(), b"{}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(paths.data_dir(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            store.list(),
            Err(Error::InsecureSecretStorePermissions)
        ));
    }
}

#[cfg(unix)]
#[test]
fn refuses_redirects_before_lock_and_after_open() {
    use std::os::unix::fs::symlink;
    let (dir, paths) = fixture();
    paths.create_config_dir().unwrap();
    paths.create_data_dir().unwrap();
    let env = HostEnv::isolated(dir.path());
    let linked = dir.path().join("link");
    symlink(paths.config_dir(), &linked).unwrap();
    for path in [
        paths.config_dir().to_owned(),
        paths.config_dir().join("nested"),
        linked.clone(),
        linked.join("a/b"),
    ] {
        assert!(matches!(
            HostPaths::with_data_dir(&env, &path),
            Err(Error::UnsafeDataDirOverlap)
        ));
    }
    let leaf = paths.data_dir().join("secrets.json");
    symlink(paths.config_dir().join("missing"), &leaf).unwrap();
    assert!(matches!(
        FileSecretStore::open(&paths),
        Err(Error::UnsafeDataDirOverlap)
    ));
    assert!(!paths.data_dir().join("process.lock").exists());
    fs::remove_file(&leaf).unwrap();
    let mut store = FileSecretStore::open(&paths).unwrap();
    for dest in [
        paths.config_dir().join("missing"),
        dir.path().join("outside"),
    ] {
        symlink(&dest, &leaf).unwrap();
        assert!(matches!(
            store.set(KEY, value()),
            Err(Error::UnsafeDataDirOverlap)
        ));
        assert!(matches!(store.list(), Err(Error::UnsafeDataDirOverlap)));
        assert!(!dest.exists());
        fs::remove_file(&leaf).unwrap();
    }
    assert_eq!(fs::read_dir(paths.config_dir()).unwrap().count(), 0);
}
