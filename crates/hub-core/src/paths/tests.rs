use super::*;

#[cfg(unix)]
use std::os::unix::fs::{symlink as link_dir, symlink as link_file};
#[cfg(windows)]
use std::os::windows::fs::{symlink_dir as link_dir, symlink_file as link_file};

fn fixture(platform: Platform) -> (tempfile::TempDir, PathBuf, HostEnv) {
    let temp = crate::private_tempdir();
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
        assert_eq!(paths.codex_home().unwrap(), home.join(".codex"));
        env.codex = Some(home.join("custom"));
        assert_eq!(
            HostPaths::resolve(&env).unwrap().codex_home().unwrap(),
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
    env.home = None;
    env.codex = None;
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(home.join(".config"), fs::Permissions::from_mode(0o700)).unwrap();
    }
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

thread_local! {
    static BEFORE_CREATE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn run_before_create() {
    if let Some(hook) = BEFORE_CREATE.take() {
        hook();
    }
}

#[test]
fn swap_after_validation_cannot_redirect_mkdir() {
    let (_temp, home, env) = fixture(Platform::Linux);
    let config = home.join(".config/agenthub");
    fs::create_dir_all(&config).unwrap();
    let shared = home.join("shared");
    fs::create_dir(&shared).unwrap();
    let paths = HostPaths::with_data_dir(&env, &shared.join("new/data")).unwrap();
    let target = config.clone();
    BEFORE_CREATE.set(Some(Box::new(move || {
        fs::remove_dir(&shared).unwrap();
        link_dir(target, shared).unwrap();
    })));
    assert!(matches!(
        paths.create_data_dir(),
        Err(Error::Io(_) | Error::UnsafeDataDirOverlap | Error::PathChanged)
    ));
    assert_eq!(fs::read_dir(config).unwrap().count(), 0);
}

#[test]
fn linux_casefold_parent_and_distinct_siblings() {
    let (_temp, home, mut env) = fixture(Platform::Linux);
    env.xdg_config = Some(home.clone());
    let alias = home.join("AGENTHUB/local");
    permissions::CASE_OVERRIDE.set(Some(false));
    assert_overlap(HostPaths::with_data_dir(&env, &alias));
    HostPaths::with_data_dir(&env, &home.join("agenthub-other")).unwrap();
    permissions::CASE_OVERRIDE.set(Some(true));
    HostPaths::with_data_dir(&env, &alias).unwrap();
    permissions::CASE_OVERRIDE.set(None);
    assert_eq!(fs::read_dir(home).unwrap().count(), 0);
}

#[test]
fn native_case_lookup_for_missing_and_existing_roots() {
    let (_temp, home, mut env) = fixture(Platform::Linux);
    env.xdg_config = Some(home.clone());
    fs::create_dir(home.join("canary")).unwrap();
    let folding = home.join("CANARY").exists();
    let candidate = home.join("AGENTHUB/local");
    if folding {
        assert_overlap(HostPaths::with_data_dir(&env, &candidate));
        assert!(!home.join("agenthub").exists());
    }
    let config = home.join("agenthub");
    fs::create_dir(&config).unwrap();
    if folding {
        assert_overlap(HostPaths::with_data_dir(&env, &candidate));
    } else {
        HostPaths::with_data_dir(&env, &candidate).unwrap();
    }
    assert_eq!(fs::read_dir(config).unwrap().count(), 0);
}

#[test]
fn config_link_swap_before_mkdir_leaves_both_targets_empty() {
    let (_temp, home, env) = fixture(Platform::Linux);
    let a = home.join("A");
    let b = home.join("B");
    let source = home.join(".config/agenthub");
    fs::create_dir(home.join(".config")).unwrap();
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    link_dir(&a, &source).unwrap();
    let paths = HostPaths::with_data_dir(&env, &b.join("new")).unwrap();
    let new_target = b.clone();
    BEFORE_CREATE.set(Some(Box::new(move || {
        #[cfg(unix)]
        fs::remove_file(&source).unwrap();
        #[cfg(windows)]
        fs::remove_dir(&source).unwrap();
        link_dir(new_target, source).unwrap();
    })));
    assert_overlap(paths.create_data_dir());
    assert!(!b.join("new").exists(), "B/new was created before refusal");
    assert_eq!(fs::read_dir(a).unwrap().count(), 0);
    assert_eq!(fs::read_dir(b).unwrap().count(), 0);
}

#[cfg(target_os = "linux")]
#[test]
fn search_only_ancestor_allows_disjoint_storage() {
    use std::os::unix::fs::PermissionsExt;
    let temp = crate::private_tempdir();
    let ancestor = temp.path().join("search");
    let home = ancestor.join("private");
    fs::create_dir_all(&home).unwrap();
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
    // As the owner, use 0111 to get the same search-only access as a
    // non-owner below a 0711 parent. Linux CI also supplies the latter.
    fs::set_permissions(&ancestor, fs::Permissions::from_mode(0o111)).unwrap();
    let result =
        HostPaths::resolve(&HostEnv::isolated(&home)).and_then(|paths| paths.create_data_dir());
    fs::set_permissions(&ancestor, fs::Permissions::from_mode(0o700)).unwrap();
    result.unwrap();
    assert!(home.join(".local/share/agenthub").is_dir());
    assert!(!home.join(".config").exists());
}

#[cfg(unix)]
#[test]
fn writable_config_parent_is_refused_before_data_creation() {
    use std::os::unix::fs::PermissionsExt;
    let (_temp, home, env) = fixture(Platform::Linux);
    let parent = home.join(".config");
    fs::create_dir(&parent).unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o777)).unwrap();
    let paths = HostPaths::resolve(&env).unwrap();
    assert!(matches!(
        paths.create_data_dir(),
        Err(Error::InsecurePermissions)
    ));
    assert!(!home.join(".local").exists());
}

#[cfg(unix)]
#[test]
fn same_name_config_replacement_changes_identity() {
    let (_temp, home, env) = fixture(Platform::Linux);
    let parent = home.join(".config");
    fs::create_dir(&parent).unwrap();
    let paths = HostPaths::resolve(&env).unwrap();
    BEFORE_CREATE.set(Some(Box::new(move || {
        fs::rename(&parent, parent.with_extension("old")).unwrap();
        fs::create_dir(&parent).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
    })));
    assert!(matches!(paths.create_data_dir(), Err(Error::PathChanged)));
    assert!(!home.join(".local").exists());
}

#[test]
fn doctor_r1_block_001_known_folder_fallback_rejects_redirect() {
    let (_temp, home, mut env) = fixture(Platform::Windows);
    let real = home.join("storage");
    let paths = HostPaths::with_data_dir(&env, &real).unwrap();
    crate::fs::CasFileWriter::update_data(&paths, Path::new("secrets.json"), |_| {
        Ok(b"invalid".to_vec())
    })
    .unwrap();
    let fallback = home.join("fallback");
    fs::create_dir(&fallback).unwrap();
    link_dir(&real, fallback.join("agenthub")).unwrap();
    env.resolver = Box::new(MockFolder(Folder::Local, Some(fallback)));
    for local in [None, Some("relative".into())] {
        env.local = local;
        let requested = HostPaths::resolve(&env).unwrap();
        let report = crate::doctor::inspect(&requested);
        let codes: Vec<_> = report.diagnostics.iter().map(|d| d.code).collect();
        assert_eq!(codes, ["unsafe_paths"]);
    }
}
