use hub_core::{fs::CasFileWriter, state::AppliedSnapshot, HostEnv, HostPaths};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

struct Home {
    root: tempfile::TempDir,
    paths: HostPaths,
}

fn write(path: impl AsRef<Path>, text: impl AsRef<[u8]>) {
    fs::create_dir_all(path.as_ref().parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[cfg(unix)]
fn mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[derive(Debug, PartialEq)]
struct Entry {
    modified: SystemTime,
    permissions: fs::Permissions,
    contents: Vec<u8>,
    link: Option<PathBuf>,
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Entry> {
    let mut result = BTreeMap::new();
    let mut todo = vec![root.to_owned()];
    while let Some(path) = todo.pop() {
        let info = path.symlink_metadata().unwrap();
        if info.is_dir() {
            todo.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
        }
        let entry = Entry {
            modified: info.modified().unwrap(),
            permissions: info.permissions(),
            contents: if info.is_file() {
                fs::read(&path).unwrap()
            } else {
                vec![]
            },
            link: fs::read_link(&path).ok(),
        };
        result.insert(path, entry);
    }
    result
}

impl Home {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        mode(root.path(), 0o700);
        let paths = HostPaths::resolve(&HostEnv::isolated(root.path())).unwrap();
        Self { root, paths }
    }

    fn configured() -> Self {
        let home = Self::new();
        home.paths.create_config_dir().unwrap();
        for name in ["hub.toml", "mcp.toml"] {
            write(home.paths.config_dir().join(name), "schema_version=1\n");
        }
        home.data("secrets.json", "{}");
        home
    }

    fn data(&self, name: &str, raw: &str) {
        CasFileWriter::update_data(&self.paths, Path::new(name), |_| Ok(raw.as_bytes().into()))
            .unwrap();
    }

    fn check(&self, expected: &[&str]) -> Value {
        self.run(expected, &[])
    }

    fn run(&self, expected: &[&str], extra: &[&str]) -> Value {
        let root = self.root.path();
        let before = snapshot(root);
        let mut report = Value::Null;
        for json in [false, true] {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_agenthub"));
            cmd.current_dir(root)
                .env_clear()
                .env("HOME", root)
                .env("USERPROFILE", root)
                .env("APPDATA", root.join("AppData/Roaming"))
                .env("LOCALAPPDATA", root.join("AppData/Local"))
                .env("CODEX_HOME", root.join("custom"))
                .env("PATH", root.join("bin"))
                .env("EMPTY", "")
                .env("PRESENT", "SYNTHETIC")
                .arg("doctor")
                .args(extra);
            if json {
                cmd.arg("--json");
            }
            let output = cmd.output().unwrap();
            let text = String::from_utf8(output.stdout).unwrap();
            assert!(!text.contains("SYNTHETIC"));
            assert!(output.stderr.is_empty());
            assert_eq!(
                output.status.code(),
                Some(if expected.is_empty() { 0 } else { 2 }),
                "{text}"
            );
            for needle in expected {
                assert!(text.contains(needle), "missing {needle} in {text}");
            }
            if json {
                report = serde_json::from_str(&text).unwrap();
                assert_eq!(report["clean"], expected.is_empty());
            }
            assert_eq!(before, snapshot(root));
        }
        report
    }
}

fn count(report: &Value, code: &str) -> usize {
    report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["code"] == code)
        .count()
}

#[test]
fn cold_home_and_invalid_store_never_initialize_or_repair_anything() {
    Home::new().check(&["data_missing", "store_missing"]);
    let home = Home::configured();
    home.check(&[]);
    home.run(
        &["unsafe_paths"],
        &["--data-dir", home.paths.config_dir().to_str().unwrap()],
    );
    let file = home.paths.data_dir().join("secrets.json");
    fs::remove_file(&file).unwrap();
    home.check(&["store_missing"]);
    for invalid in [
        "SYNTHETIC",
        "[]",
        r#"{"invalid":"SYNTHETIC"}"#,
        r#"{"secret://a/b":""}"#,
        r#"{"secret://a/b":42}"#,
        r#"{"secret://backup/tx/invalid/a/b":"SYNTHETIC"}"#,
        r#"{"secret://a/b":"SYNTHETIC","secret://a/b":"other"}"#,
    ] {
        home.data("secrets.json", invalid);
        home.check(&["store_malformed"]);
    }
    #[cfg(unix)]
    {
        mode(&file, 0o644);
        home.check(&["store_permissions"]);
        mode(home.paths.data_dir(), 0o755);
        home.check(&["data_permissions"]);
    }
}

#[test]
fn checks_current_and_applied_bindings_and_only_live_journals() {
    let home = Home::configured();
    write(
        home.paths.config_dir().join("mcp.toml"),
        r#"schema_version=1
[servers.demo]
command="SYNTHETIC"
secret_env={ A="env://EMPTY", B="env://PRESENT", C="secret://demo/token" }
[servers.demo.harnesses.codex]
secret_env={ D="env://MISSING_WITH_A_VERY_LONG_VALID_NAME" }
"#,
    );
    let mut snapshot = AppliedSnapshot::empty(&home.paths);
    snapshot.servers.insert("old".into(),serde_json::from_value(json!({
        "url":"https://example.org","secret_headers":{"A":"secret://old/key","B":"env://SNAPSHOT_ONLY"}
    })).unwrap());
    home.data(
        "applied-mcp.json",
        &serde_json::to_string(&snapshot).unwrap(),
    );
    let backup = "secret://backup/tx/claude/demo/token";
    let owner = json!({"keys":{},"choices":{}});
    fs::create_dir_all(home.paths.data_dir().join("backups")).unwrap();
    home.data(
        "state.json",
        &json!({"targets":{},"active":["tx"]}).to_string(),
    );
    home.data(
        "backups/tx.journal.json",
        &json!({
            "tx_id":"tx","created_at":1,"files":[{
                "harness":"claude","path":home.root.path().join(".claude.json"),
                "before":owner,"after":owner,"edits":{"demo":{"secret_refs":[backup]}}
            }]
        })
        .to_string(),
    );
    home.data("backups/expired.journal.json", "SYNTHETIC");
    let report = home.check(&[
        "binary_missing",
        "secret_missing",
        "backup_key_missing",
        "unresolved_env",
        "MISSING_WITH_A_VERY_LONG_VALID_NAME",
        "EMPTY",
        "SNAPSHOT_ONLY",
    ]);
    assert_eq!(count(&report, "unresolved_env"), 3);
    assert_eq!(count(&report, "secret_missing"), 2);
    assert_eq!(count(&report, "journal_invalid"), 0);
    home.data("secrets.json",&json!({(backup):"SYNTHETIC","secret://demo/token":"SYNTHETIC","secret://old/key":"SYNTHETIC"}).to_string());
    let report = home.check(&["unresolved_env"]);
    assert_eq!(
        count(&report, "secret_missing") + count(&report, "backup_key_missing"),
        0
    );
}

#[test]
fn skills_profiles_and_all_legacy_surfaces_are_value_free() {
    let home = Home::configured();
    let root = home.root.path();
    let config = home.paths.config_dir();
    write(
        config.join("hub.toml"),
        "schema_version=1\n[[skills.external_sources]]\nid='extra'\npath='~/extra'",
    );
    write(
        config.join("mcp.toml"),
        "schema_version=1\n[servers.demo]\ncommand='SYNTHETIC'",
    );
    let header = "---\nname: demo\ndescription: >-\n  SYNTHETIC\n---\n"
        .replace("\r\n", "\n")
        .replace('\n', "\r\n");
    let exact = format!("{header}{}", "a".repeat(24000 - header.len()));
    write(config.join("skills/demo/SKILL.md"), &exact);
    write(root.join("extra/large/SKILL.md"), format!("{exact}é"));
    write(
        root.join(".agents/skills/missing/SKILL.md"),
        "---\nname: test\nmetadata:\n  description: hidden\n---\ndescription: SYNTHETIC",
    );
    write(root.join("custom/config.toml"),"[features]\nomit_skill_descriptions=true\n[profiles.SYNTHETIC.mcp_servers.demo]\ncommand='SYNTHETIC'");
    let linked = root.join("custom/SYNTHETIC.config.toml");
    let profile = "[mcp_servers.demo]\ncommand='SYNTHETIC'";
    #[cfg(unix)]
    {
        write(root.join("profile.toml"), profile);
        std::os::unix::fs::symlink("../profile.toml", linked).unwrap();
    }
    #[cfg(windows)]
    write(linked, profile);
    let names = [
        ".claude.json.backup",
        ".claude.json.bak-1",
        ".claude/backups/SYNTHETIC",
        "custom/config.toml.bak1",
        ".gemini/config/mcp_config.json.bak",
        ".gemini/antigravity/mcp_config.json.bak2",
        ".gemini/config/SYNTHETIC.recovery",
        ".gemini/antigravity/other.recovery",
    ];
    for name in names {
        let file = root.join(name);
        write(
            &file,
            if name.starts_with("custom") {
                "api_key='SYNTHETIC'"
            } else {
                r#"{"env":{"A":"SYNTHETIC"}}"#
            },
        );
        #[cfg(unix)]
        mode(&file, 0o644);
    }
    let report = home.check(&[
        "skill_oversized",
        "skill_frontmatter",
        "omit_skill_descriptions",
        "embedded_profile",
        "linked_profile",
        "backup_secret",
        "Rotate",
        "Claude",
        "Codex",
        "Antigravity",
    ]);
    assert_eq!(count(&report, "skill_oversized"), 1);
    assert_eq!(count(&report, "skill_frontmatter"), 1);
    assert_eq!(count(&report, "backup_secret"), names.len());
    #[cfg(unix)]
    assert_eq!(count(&report, "backup_permissions"), names.len());
}

#[cfg(unix)]
#[test]
fn dangling_skills_wrong_migrations_and_backup_redirects() {
    use std::os::unix::fs::symlink;
    let home = Home::configured();
    let root = home.root.path();
    write(
        home.paths.config_dir().join("hub.toml"),
        "schema_version=1\n[[skills.external_sources]]\nid='extra'\npath='~/extra'",
    );
    for dir in [
        ".agents/skills",
        ".claude/skills",
        ".gemini/config/skills",
        ".gemini/antigravity/skills",
        ".gemini/skills",
        ".codex/skills",
        "custom/skills",
        "extra",
    ] {
        fs::create_dir_all(root.join(dir)).unwrap();
        symlink("missing", root.join(dir).join("SYNTHETIC")).unwrap();
    }
    fs::create_dir_all(home.paths.config_dir().join("skills")).unwrap();
    symlink("missing", home.paths.config_dir().join("skills/link")).unwrap();
    write(root.join("outside"), "api_key='SYNTHETIC'");
    symlink(
        root.join("outside"),
        root.join(".gemini/antigravity/mcp_config.json"),
    )
    .unwrap();
    symlink("missing", root.join(".gemini/antigravity/missing")).unwrap();
    write(root.join(".gemini/config/skills.json"), "{}");
    symlink(
        "../config/skills.json",
        root.join(".gemini/antigravity/skills.json"),
    )
    .unwrap();
    symlink("outside", root.join(".claude.json.backup")).unwrap();
    symlink("missing", root.join("custom/config.toml.bak")).unwrap();
    fs::hard_link(
        root.join("outside"),
        root.join(".gemini/config/file.recovery"),
    )
    .unwrap();
    fs::create_dir_all(root.join("other")).unwrap();
    write(root.join("other/backup"), "api_key='SYNTHETIC'");
    symlink("../other", root.join(".claude/backups")).unwrap();
    let report = home.check(&[
        "migration_link",
        "skill_dangling",
        "backup_skipped",
        "scan_skipped",
    ]);
    assert_eq!(count(&report, "skill_dangling"), 9);
    assert_eq!(count(&report, "migration_link"), 2);
    assert_eq!(count(&report, "backup_skipped"), 3);
    assert_eq!(count(&report, "backup_secret"), 0);
    let store = home.paths.data_dir().join("secrets.json");
    fs::remove_file(&store).unwrap();
    symlink(root.join("outside"), store).unwrap();
    home.check(&["unsafe_paths"]);
}

#[cfg(unix)]
#[test]
fn path_inspection_never_runs_commands() {
    let home = Home::configured();
    write(
        home.paths.config_dir().join("mcp.toml"),
        "schema_version=1\n[servers.demo]\ncommand='example'\n[servers.system]\ncommand='sh'",
    );
    let exe = home.root.path().join("bin/example");
    write(&exe, "#!/bin/sh\necho ran > ran\n");
    mode(&exe, 0o600);
    home.check(&["binary_missing", "gui_path_only"]);
    mode(&exe, 0o700);
    let report = home.check(&[]);
    assert_eq!(count(&report, "shell_path_only"), 1);
}

#[cfg(windows)]
#[test]
fn broad_windows_dacl_and_batch_wrapper_are_rejected() {
    let home = Home::configured();
    write(
        home.paths.config_dir().join("mcp.toml"),
        "schema_version=1\n[servers.demo]\ncommand='example'",
    );
    write(home.root.path().join("bin/example.cmd"), "SYNTHETIC");
    home.check(&["batch_wrapper"]);
    let broad = home.root.path().join("broad");
    write(&broad, "{}");
    let store = home.paths.data_dir().join("secrets.json");
    fs::remove_file(&store).unwrap();
    fs::rename(broad, store).unwrap();
    home.check(&["store_permissions"]);
    let dir = home.root.path().join("inherited");
    fs::create_dir(&dir).unwrap();
    home.run(
        &["data_permissions"],
        &["--data-dir", dir.to_str().unwrap()],
    );
}

#[cfg(unix)]
#[test]
fn redirected_data_directory_is_never_treated_as_the_requested_store() {
    let home = Home::configured();
    let data = home.paths.data_dir();
    let other = home.root.path().join("other");
    fs::rename(data, &other).unwrap();
    std::os::unix::fs::symlink(other, data).unwrap();
    home.check(&["unsafe_paths"]);
    home.run(&["unsafe_paths"], &["--data-dir", data.to_str().unwrap()]);
}
