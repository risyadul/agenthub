use super::*;

#[cfg(unix)]
use std::os::unix::fs::{symlink as link_dir, symlink as link_file};
#[cfg(windows)]
use std::os::windows::fs::{symlink_dir as link_dir, symlink_file as link_file};

fn fixture(platform: Platform) -> (tempfile::TempDir, PathBuf, HostEnv) {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let mut env = HostEnv::isolated(&home);
    env.platform = platform;
    (temp, home, env)
}

#[test]
fn split_roots_and_codex_home_on_each_platform() {
    for (os, config, data) in [
        (
            Platform::Mac,
            ".config/agenthub",
            "Library/Application Support/agenthub",
        ),
        (Platform::Linux, ".config/agenthub", ".local/share/agenthub"),
        (
            Platform::Windows,
            "AppData/Roaming/agenthub/config",
            "AppData/Local/agenthub",
        ),
    ] {
        let (_temp, home, mut env) = fixture(os);
        let paths = HostPaths::resolve(&env).unwrap();
        assert_eq!(paths.config_dir(), home.join(config));
        assert_eq!(paths.data_dir(), home.join(data));
        assert_eq!(paths.codex_home(), home.join(".codex"));
        env.codex = Some(home.join("custom"));
        assert_eq!(
            HostPaths::resolve(&env).unwrap().codex_home(),
            home.join("custom")
        );
        assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
    }
}

#[test]
fn only_absolute_xdg_overrides_on_linux() {
    let (_temp, home, mut env) = fixture(Platform::Linux);
    for invalid in ["", "relative"] {
        env.xdg_data = Some(invalid.into());
        env.xdg_config = Some(invalid.into());
        let paths = HostPaths::resolve(&env).unwrap();
        assert_eq!(paths.config_dir(), home.join(".config/agenthub"));
        assert_eq!(paths.data_dir(), home.join(".local/share/agenthub"));
    }
    env.xdg_data = Some(home.join("runtime"));
    env.xdg_config = Some(home.join("tracked"));
    let paths = HostPaths::resolve(&env).unwrap();
    assert_eq!(paths.config_dir(), home.join("tracked/agenthub"));
    assert_eq!(paths.data_dir(), home.join("runtime/agenthub"));
    env.platform = Platform::Mac;
    let paths = HostPaths::resolve(&env).unwrap();
    assert_eq!(paths.config_dir(), home.join(".config/agenthub"));
    assert_eq!(
        paths.data_dir(),
        home.join("Library/Application Support/agenthub")
    );
}

struct MockFolder(Folder, Option<PathBuf>);

impl FolderResolver for MockFolder {
    fn lookup(&self, folder: Folder) -> Option<PathBuf> {
        assert_eq!(self.0, folder);
        self.1.clone()
    }
}

#[test]
fn stripped_or_invalid_home_and_known_folders_require_absolute_fallbacks() {
    for (os, folder, name) in [
        (Platform::Mac, Folder::UnixHome, "HOME"),
        (Platform::Linux, Folder::UnixHome, "HOME"),
        (Platform::Windows, Folder::Roaming, "APPDATA"),
        (Platform::Windows, Folder::Local, "LOCALAPPDATA"),
    ] {
        let (_temp, home, mut env) = fixture(os);
        for invalid in [None, Some("".into()), Some("relative".into())] {
            match folder {
                Folder::UnixHome => env.home = invalid,
                Folder::Local => env.local = invalid,
                Folder::Roaming => env.roaming = invalid,
            }
            for missing in [None, Some("".into()), Some("relative".into())] {
                env.resolver = Box::new(MockFolder(folder, missing));
                assert!(
                    matches!(HostPaths::resolve(&env), Err(Error::MissingDirectory(key)) if key == name)
                );
            }
            let fallback = home.join("fallback");
            env.resolver = Box::new(MockFolder(folder, Some(fallback.clone())));
            let paths = HostPaths::resolve(&env).unwrap();
            match folder {
                Folder::UnixHome => {
                    assert_eq!(paths.config_dir(), fallback.join(".config/agenthub"))
                }
                Folder::Local => assert_eq!(paths.data_dir(), fallback.join("agenthub")),
                Folder::Roaming => assert_eq!(paths.config_dir(), fallback.join("agenthub/config")),
            }
        }
    }
}

#[test]
fn explicit_data_dir_still_requires_current_roaming_config() {
    let (_temp, home, mut env) = fixture(Platform::Windows);
    env.roaming = None;
    env.local = None;
    let data = home.join("runtime");
    assert!(matches!(
        HostPaths::with_data_dir(&env, &data),
        Err(Error::MissingDirectory("APPDATA"))
    ));
    env.resolver = Box::new(MockFolder(Folder::Roaming, Some(data.clone())));
    assert_overlap(HostPaths::with_data_dir(
        &env,
        &data.join("agenthub/config/local"),
    ));
    assert_eq!(
        HostPaths::with_data_dir(&env, &data).unwrap().data_dir(),
        data
    );
}

fn assert_overlap<T>(result: Result<T, Error>) {
    assert!(matches!(result, Err(Error::UnsafeDataDirOverlap)));
}

#[test]
fn explicit_paths_are_absolute_canonical_directories_without_fallback() {
    let (_temp, home, env) = fixture(Platform::Linux);
    let file = home.join("file");
    fs::write(&file, "").unwrap();
    for input in [Path::new(""), Path::new("relative"), &file] {
        assert!(matches!(
            HostPaths::with_data_dir(&env, input),
            Err(Error::InvalidDataDir)
        ));
    }
    let paths =
        HostPaths::with_data_dir(&env, &home.join("missing/../.config/agenthub-other")).unwrap();
    assert_eq!(paths.data_dir(), home.join(".config/agenthub-other"));
    assert!(!paths.data_dir().exists());
    for invalid in [Path::new(""), Path::new("../outside"), &home] {
        assert!(matches!(
            paths.destination(invalid),
            Err(Error::InvalidDestination)
        ));
    }
}

#[test]
fn equal_nested_and_normalized_roots_leave_config_absent() {
    let (_temp, home, mut env) = fixture(Platform::Linux);
    let config = home.join(".config/agenthub");
    for data in [
        config.clone(),
        config.join("local"),
        home.join("absent/../.config/agenthub/local"),
    ] {
        assert_overlap(HostPaths::with_data_dir(&env, &data));
    }
    env.xdg_data = Some(home.join(".config"));
    assert_overlap(HostPaths::resolve(&env));
    assert_eq!(fs::read_dir(home).unwrap().count(), 0);
}

#[test]
fn linked_roots_missing_leaf_and_changed_ancestor_leave_config_empty() {
    let (_temp, home, env) = fixture(Platform::Linux);
    let config = home.join(".config/agenthub");
    fs::create_dir_all(&config).unwrap();
    let link = home.join("alias");
    let before_link = HostPaths::with_data_dir(&env, &link.join("new/data")).unwrap();
    link_dir(&config, &link).unwrap();
    assert_overlap(HostPaths::with_data_dir(&env, &link));
    assert_overlap(HostPaths::with_data_dir(&env, &link.join("new/data")));
    assert_overlap(HostPaths::with_data_dir(
        &env,
        &home.join("missing/../alias/local"),
    ));
    assert_overlap(before_link.create_data_dir());
    assert_eq!(fs::read_dir(config).unwrap().count(), 0);
}

#[test]
fn config_symlink_and_linked_destinations_are_resolved_separately() {
    let (_temp, home, env) = fixture(Platform::Linux);
    let config = home.join("tracked");
    fs::create_dir(&config).unwrap();
    fs::create_dir(home.join(".config")).unwrap();
    link_dir(&config, home.join(".config/agenthub")).unwrap();
    assert_overlap(HostPaths::with_data_dir(&env, &config));
    let paths = HostPaths::resolve(&env).unwrap();
    paths.create_data_dir().unwrap();
    let target = config.join("existing");
    link_file(&target, paths.data_dir().join("secrets.json")).unwrap();
    assert_overlap(paths.destination(Path::new("secrets.json")));
    assert_eq!(fs::read_dir(&config).unwrap().count(), 0);
    fs::write(&target, "unchanged").unwrap();
    link_dir(&config, paths.data_dir().join("run")).unwrap();
    for name in [
        "secrets.json",
        "run/process.lock",
        "run/new/.agenthub-tmp-1",
    ] {
        assert_overlap(paths.destination(Path::new(name)));
    }
    assert_eq!(fs::read_to_string(target).unwrap(), "unchanged");
    assert_eq!(fs::read_dir(config).unwrap().count(), 1);
}

#[test]
fn refuse_unresolved_links_and_destinations_outside_data() {
    let (_temp, home, env) = fixture(Platform::Linux);
    let paths = HostPaths::resolve(&env).unwrap();
    paths.create_data_dir().unwrap();
    let target = home.join("outside");
    let file = Path::new("secrets.json");
    link_file(&target, paths.data_dir().join(file)).unwrap();
    assert!(paths.destination(file).is_err());
    assert!(!target.exists());
    fs::write(&target, "").unwrap();
    assert!(matches!(
        paths.destination(file),
        Err(Error::InvalidDestination)
    ));
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn refuse_case_aliases_even_for_missing_components() {
    let (_temp, home, env) = fixture(Platform::Linux);
    assert_overlap(HostPaths::with_data_dir(
        &env,
        &home.join(".CONFIG/AGENTHUB/new"),
    ));
}
