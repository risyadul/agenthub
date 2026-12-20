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
    len: u64,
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
            len: info.len(),
            contents: if info.is_file() && info.len() <= 64 * 1024 {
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

    fn command(&self) -> Command {
        let root = self.root.path();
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
            .env("PRESENT", "SYNTHETIC");
        cmd
    }

    // Wait for each writer to release its process lock before inspecting files.
    fn prepare(&self, args: &[&str]) {
        let result = self.command().args(args).output().unwrap();
        assert!(result.status.success(), "fixture command failed: {args:?}");
    }

    fn check(&self, expected: &[&str]) -> Value {
        self.run(expected, &[])
    }

    fn run(&self, expected: &[&str], extra: &[&str]) -> Value {
        self.outputs(expected, extra).1
    }

    fn outputs(&self, expected: &[&str], extra: &[&str]) -> (String, Value) {
        let mut human = String::new();
        let root = self.root.path();
        let before = snapshot(root);
        let mut report = Value::Null;
        for json in [false, true] {
            let mut cmd = self.command();
            cmd.arg("doctor").args(extra);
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
            } else {
                human = text;
            }
            assert_eq!(before, snapshot(root));
        }
        (human, report)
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

#[cfg(unix)]
#[test]
fn doctor_r1_block_001_rejects_linked_ancestors_and_trailing_components() {
    use std::os::unix::fs::symlink;
    let home = Home::configured();
    home.data("secrets.json", "invalid");
    let data = home.paths.data_dir();
    let link = home.root.path().join("linked");
    let ancestor = home.root.path().join("ancestor");
    symlink(data, &link).unwrap();
    symlink(data.parent().unwrap(), &ancestor).unwrap();
    for path in [link.join("."), link.join(""), ancestor.join("agenthub")] {
        let (human, report) =
            home.outputs(&["unsafe_paths"], &["--data-dir", path.to_str().unwrap()]);
        assert_eq!(human.lines().count(), 1);
        assert!(!human.contains("store_malformed"));
        assert_eq!(report["diagnostics"].as_array().unwrap().len(), 1);
        assert_eq!(report["diagnostics"][0]["code"], "unsafe_paths");
    }
}

#[test]
fn doctor_r1_block_002_missing_reference_labels_do_not_echo_components() {
    let home = Home::configured();
    let prefixed = ["gh", "p_", "SYNTHETIC"].concat();
    let long = "SYNTHETIC".repeat(4);
    write(
        home.paths.config_dir().join("mcp.toml"),
        format!(
            r#"schema_version=1
[servers.demo]
command="example"
secret_env={{ A="secret://{prefixed}/field", B="secret://{long}/field", C="env://REQUIRED_NAME" }}
"#
        ),
    );
    let report = home.check(&["secret_missing", "REQUIRED_NAME"]);
    assert_eq!(count(&report, "secret_missing"), 2);
}

#[test]
fn doctor_r1_block_003_sparse_inputs_are_bounded() {
    let home = Home::configured();
    let root = home.root.path();
    let file = root.join(".agents/skills/example/SKILL.md");
    write(&file, "");
    let sparse = fs::File::create(&file).unwrap();
    sparse.set_len(24_001).unwrap();
    let report = home.check(&["skill_oversized"]);
    assert_eq!(count(&report, "skill_frontmatter"), 0);
    sparse.set_len(8 * 1024 * 1024).unwrap();
    let backup = root.join(".claude.json.backup");
    fs::File::create(backup)
        .unwrap()
        .set_len(8 * 1024 * 1024)
        .unwrap();
    let report = home.check(&["skill_oversized", "backup_incomplete", "Rotate"]);
    assert_eq!(count(&report, "skill_frontmatter"), 0);
}

#[test]
fn doctor_r1_block_003_text_limit_applies_to_configs_and_profiles() {
    let home = Home::configured();
    let profile = home.root.path().join("custom/large.config.toml");
    let text = " ".repeat(4 * 1024 * 1024);
    write(&profile, &text);
    home.check(&[]);
    write(&profile, format!("{text} "));
    write(
        home.paths.config_dir().join("mcp.toml"),
        format!("schema_version=1\n{text}"),
    );
    home.check(&["config_invalid", "profile_unreadable"]);
}

#[cfg(target_os = "linux")]
#[test]
fn doctor_r1_block_004_search_only_parent_keeps_harness_scans() {
    let home = Home::configured();
    write(home.root.path().join(".claude.json.backup"), "{}");
    write(
        home.root.path().join(".agents/skills/demo/SKILL.md"),
        "missing",
    );
    let report = home.check(&["legacy_backup", "skill_frontmatter"]);
    assert_eq!(count(&report, "scan_skipped"), 0);
}

#[test]
fn doctor_r1_block_005_collects_deduplicated_live_rollback_bindings() {
    let home = Home::configured();
    fs::create_dir_all(home.paths.data_dir().join("backups")).unwrap();
    home.data(
        "state.json",
        &json!({"targets":{},"active":["active"]}).to_string(),
    );
    for tx in ["active", "expired"] {
        let previous = json!({
            "local":{"command":"example","secret_env":{"A":format!("secret://{tx}/first"),"B":"env://EMPTY"}},
            "remote":{"url":"https://example.org","secret_headers":{"A":format!("secret://{tx}/first"),"B":format!("secret://{tx}/second"),"C":format!("env://{tx}"),"D":"env://EMPTY"}}
        });
        home.data(
            &format!("backups/{tx}.journal.json"),
            &json!({
                "tx_id":tx,"created_at":1,"runtime_before":previous,"files":[]
            })
            .to_string(),
        );
    }
    let report = home.check(&["secret_missing", "unresolved_env", "EMPTY", "active"]);
    assert_eq!(count(&report, "secret_missing"), 2);
    assert_eq!(count(&report, "unresolved_env"), 2);
    assert_eq!(count(&report, "backup_key_missing"), 0);
    assert!(!report.to_string().contains("expired"));
}

#[test]
fn doctor_r1_warn_001_validates_specs_and_common_snapshot() {
    let home = Home::configured();
    let mut snapshot = serde_json::to_value(AppliedSnapshot::empty(&home.paths)).unwrap();
    snapshot["servers"] = json!({"demo":{}});
    home.data("applied-mcp.json", &snapshot.to_string());
    home.check(&["snapshot_invalid"]);
    snapshot["servers"] = json!({});
    snapshot["harnesses"] = json!({"codex":{"demo":{"command":"example"}}});
    home.data("applied-mcp.json", &snapshot.to_string());
    home.check(&["snapshot_invalid"]);
}

#[test]
fn doctor_r1_warn_002_explicit_stdio_overrides_base_url() {
    let home = Home::configured();
    write(
        home.paths.config_dir().join("mcp.toml"),
        r#"schema_version=1
[servers.demo]
transport="http"
url="https://example.org"
[servers.demo.harnesses.codex]
type="stdio"
command="unavailable-example"
"#,
    );
    home.check(&["binary_missing"]);
}

#[cfg(unix)]
#[test]
fn doctor_r1_warn_002_owner_cannot_use_other_execute_bit() {
    use std::os::unix::fs::MetadataExt;
    let home = Home::configured();
    let exe = home.root.path().join("bin/example");
    write(&exe, "example");
    if exe.metadata().unwrap().uid() == 0 {
        return;
    } // Root can use any execute bit.
    mode(&exe, 0o601);
    write(
        home.paths.config_dir().join("mcp.toml"),
        "schema_version=1\n[servers.demo]\ncommand='example'",
    );
    home.check(&["binary_missing"]);
}

#[cfg(windows)]
#[test]
fn doctor_r1_warn_002_configured_batch_only_path_excludes_inherited_exe() {
    let home = Home::configured();
    write(home.root.path().join("bin/example.exe"), "example");
    let wrappers = home.root.path().join("wrappers");
    write(wrappers.join("example.cmd"), "example");
    write(
        home.paths.config_dir().join("mcp.toml"),
        format!(
            "schema_version=1\n[servers.demo]\ncommand='example'\nenv={{PATH='{}'}}",
            wrappers.display()
        ),
    );
    home.check(&["batch_wrapper"]);
}

#[test]
fn doctor_r1_warn_003_required_fields_are_yaml_strings() {
    let home = Home::configured();
    let file = home.root.path().join(".agents/skills/demo/SKILL.md");
    for invalid in [
        "Null",
        "NULL",
        "'unfinished",
        r#""unfinished"#,
        "false",
        "42",
        "[]",
    ] {
        write(
            &file,
            format!("---\nname: demo\ndescription: {invalid}\n---"),
        );
        home.check(&["skill_frontmatter"]);
    }
    for valid in [
        r#""null""#,
        "'null'",
        "'example # detail'",
        "|-\n  text",
        ">\n  text",
    ] {
        write(&file, format!("---\nname: demo\ndescription: {valid}\n---"));
        home.check(&[]);
    }
}

#[test]
fn doctor_r1_warn_004_profile_can_also_be_a_backup() {
    let home = Home::configured();
    write(
        home.paths.config_dir().join("mcp.toml"),
        "schema_version=1\n[servers.demo]\nurl='https://example.org'",
    );
    write(
        home.root.path().join("custom/team.bak.config.toml"),
        "[features]\nomit_skill_descriptions=true\n[mcp_servers.demo]\ncommand='example'",
    );
    home.check(&["legacy_backup", "linked_profile", "omit_skill_descriptions"]);
}

fn check_description(value: &str, newline: &str, valid: bool) {
    let home = Home::configured();
    let header = format!("---\nname: review\ndescription: {value}\n---\n")
        .replace("\r\n", "\n")
        .replace('\n', newline);
    write(
        home.root.path().join(".agents/skills/review/SKILL.md"),
        header,
    );

    if valid {
        let (text, report) = home.outputs(&[], &[]);
        assert_eq!(text.trim(), "No problems found.");
        assert_eq!(report, json!({"clean":true,"diagnostics":[]}));
    } else {
        let report = home.check(&["skill_frontmatter"]);
        assert_eq!(report["clean"], false);
        assert_eq!(count(&report, "skill_frontmatter"), 1);
    }
}

#[test]
fn doctor_r2_warn_003_wrapped_double_quotes() {
    for newline in ["\n", "\r\n"] {
        check_description("\"Review changes\n  before merging.\"", newline, true);
        check_description("\"Review changes\\\n  before merging.\"\n", newline, true);
        check_description(
            "\"Review \\\"notes\\\"\n  and # details.\"\t# comment",
            newline,
            true,
        );
    }
}

#[test]
fn doctor_r2_warn_003_wrapped_single_quotes() {
    for newline in ["\n", "\r\n"] {
        check_description("'Review changes\n  before merging.'", newline, true);
        check_description(
            "'Review the team''s\n  notes # first.' # comment",
            newline,
            true,
        );
    }
}

#[test]
fn doctor_r2_warn_003_commented_nulls() {
    for newline in ["\n", "\r\n"] {
        for null in ["Null", "~", "null", "NULL"] {
            check_description(&format!("{null}\t# comment"), newline, false);
        }
        for description in ["\"null\"", "\"a # b\"", "review#notes", "Review\t# comment"] {
            check_description(description, newline, true);
        }
    }
}

#[test]
fn doctor_r2_warn_003_empty_and_unterminated_quotes() {
    for newline in ["\n", "\r\n"] {
        for description in [
            "\"\n  \"",
            "'\n  '",
            "\"Review\n  changes",
            "'Review\n  changes",
        ] {
            check_description(description, newline, false);
        }
    }
}

#[cfg(unix)]
#[test]
fn doctor_r4_adopted_mount_checks_only_included_skills() {
    use std::os::unix::fs::symlink;
    let home = Home::configured();
    let root = home.root.path().canonicalize().unwrap();
    let skills = root.join(".claude/skills");
    fs::create_dir_all(&skills).unwrap();
    let selected = root.join("kit/selected");
    write(
        selected.join("SKILL.md"),
        "---\nname: selected\ndescription: Example\n---\n",
    );
    write(root.join("kit/other/SKILL.md"), "Unrelated file");
    symlink(root.join("missing"), root.join("kit/other/broken")).unwrap();
    symlink(&selected, skills.join("selected")).unwrap();
    symlink(root.join("missing"), skills.join("broken")).unwrap();
    home.prepare(&["adopt"]);
    let hub = fs::read_to_string(home.paths.config_dir().join("hub.toml")).unwrap();
    assert!(hub.contains("include") && hub.contains("selected"));
    assert!(home.paths.data_dir().join("dangling-skills.json").is_file());
    let report = home.check(&["skill_dangling"]);
    assert_eq!(count(&report, "skill_dangling"), 1);
    assert_eq!(count(&report, "skill_frontmatter"), 0);
    fs::remove_file(skills.join("broken")).unwrap();
    home.check(&[]);
    write(selected.join("SKILL.md"), "Missing header");
    assert_eq!(
        count(&home.check(&["skill_frontmatter"]), "skill_frontmatter"),
        1
    );
}

#[test]
fn doctor_r4_include_cannot_expand_to_siblings_or_escape_the_mount() {
    let home = Home::configured();
    let root = home.root.path();
    write(root.join("kit/other/SKILL.md"), "Unrelated");
    write(root.join("outside/SKILL.md"), "Unrelated");
    let config = home.paths.config_dir().join("hub.toml");
    for include in ["[]", "['../outside']", "[false]", "'other'", "['missing']"] {
        write(&config,format!("schema_version=1\n[[skills.external_sources]]\nid='kit'\npath='~/kit'\ninclude={include}\n"));
        if include == "[]" {
            home.check(&[]);
        } else {
            let report = home.check(&["skill_source"]);
            assert_eq!(count(&report, "skill_frontmatter"), 0);
        }
    }
}

#[test]
fn doctor_r4_sync_and_eject_journals_remain_readable() {
    let home = Home::configured();
    let config = home.paths.config_dir();
    write(config.join("hub.toml"),"schema_version=1\nenabled_harnesses=['claude']\n[skills.overrides.guide]\nmanual_only=true\nhide_from_menu=true\n");
    let markdown = config.join("skills/guide/SKILL.md");
    write(&markdown, "---\nname: guide\ndescription: Example\n---\n");
    write(
        config.join("mcp.toml"),
        r#"schema_version=1
[servers.direct]
url="https://example.invalid/direct"
[servers.private]
url="https://example.invalid/service"
secret_headers={Input="env://PRESENT"}
[servers.other]
url="https://example.invalid/other"
"#,
    );
    let target = home
        .root
        .path()
        .canonicalize()
        .unwrap()
        .join(".claude.json");
    CasFileWriter::default()
        .update(&target, |_| {
            Ok(br#"{"mcpServers":{"other":{"command":"external"}}}"#.to_vec())
        })
        .unwrap();
    home.prepare(&["sync", "--collision", "other=exclude"]);
    assert!(fs::read_to_string(&markdown)
        .unwrap()
        .contains("disable-model-invocation: true"));
    assert!(home
        .root
        .path()
        .join(".claude/skills/guide/SKILL.md")
        .is_file());
    home.check(&[]);
    home.prepare(&["eject", "other"]);
    home.check(&[]);
    home.prepare(&["eject", "--all", "--secrets", "omit", "--copy-skills"]);
    home.check(&[]);
    let data = home.paths.data_dir();
    let ledger: hub_core::state::Ledger =
        serde_json::from_slice(&fs::read(data.join("state.json")).unwrap()).unwrap();
    let journals: Vec<hub_core::state::Journal> = ledger
        .active
        .iter()
        .map(|tx| {
            serde_json::from_slice(
                &fs::read(data.join("backups").join(format!("{tx}.journal.json"))).unwrap(),
            )
            .unwrap()
        })
        .collect();
    assert!(journals
        .iter()
        .any(|j| j.skills.is_some() && !j.detached_skills));
    assert!(journals.iter().any(|j| j.detached_skills));
    assert!(journals
        .iter()
        .any(|j| j.omitted_secrets && j.detached.contains_key("direct")));
    assert!(journals
        .iter()
        .flat_map(|j| &j.files)
        .any(|f| f.edits.is_empty() && !f.before.choices.is_empty() && f.after.choices.is_empty()));
}
