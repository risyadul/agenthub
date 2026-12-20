use hub_core::{permissions::assert_private_file, HostEnv, HostPaths};
use serde_json::{json, Value};
use std::{fs, path::PathBuf, process::Command};
use tempfile::TempDir;

struct Fixture {
    home: TempDir,
    paths: HostPaths,
    target: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
        }
        let paths = HostPaths::resolve(&HostEnv::isolated(home.path())).unwrap();
        let target = paths
            .harness_destination(&home.path().join(".claude.json"))
            .unwrap();
        Self {
            home,
            paths,
            target,
        }
    }

    fn run(&self, args: &[&str], code: i32) -> String {
        self.with_stdin(args, code, b"")
    }

    fn run_with_codex_home(&self, codex: &std::path::Path, args: &[&str], code: i32) -> String {
        self.invoke(codex, args, code, b"")
    }

    fn with_stdin(&self, args: &[&str], code: i32, input: &[u8]) -> String {
        self.invoke(&self.home.path().join("custom"), args, code, input)
    }

    fn command(&self, args: &[&str]) -> Command {
        let root = self.home.path();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agenthub"));
        command
            .current_dir(root)
            .env_clear()
            .env("HOME", root)
            .env("CODEX_HOME", root.join("custom"))
            .env("USERPROFILE", root)
            .env("APPDATA", root.join("AppData/Roaming"))
            .env("LOCALAPPDATA", root.join("AppData/Local"))
            .env("PATH", root.join("bin"))
            .args(args);
        command
    }

    fn invoke(&self, codex: &std::path::Path, args: &[&str], code: i32, input: &[u8]) -> String {
        use std::{io::Write, process::Stdio};
        let mut child = self
            .command(args)
            .env("CODEX_HOME", codex)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if !input.is_empty() {
            // An unsafe root can be rejected before the child opens stdin.
            if let Err(error) = child.stdin.take().unwrap().write_all(input) {
                assert_ne!(code, 0);
                assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
            }
        }
        let output = child.wait_with_output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap()
        );
        assert!(
            !text.contains("SYNTHETIC"),
            "leaked synthetic value for {args:?}"
        );
        assert_eq!(output.status.code(), Some(code), "{args:?}: {text}");
        text
    }

    fn configure(&self, body: &str) {
        self.run(&["init"], 0);
        fs::write(
            self.paths.config_dir().join("mcp.toml"),
            format!("schema_version=1\n[servers.demo]\n{body}\n"),
        )
        .unwrap();
    }

    fn document(&self) -> Value {
        serde_json::from_slice(&fs::read(&self.target).unwrap()).unwrap()
    }

    fn seed(&self, value: &Value) {
        hub_core::fs::CasFileWriter::default()
            .update(&self.target, |_| Ok(value.to_string().into_bytes()))
            .unwrap();
    }

    fn check_storage(&self) {
        for dir in [
            self.paths.config_dir().to_owned(),
            self.paths.data_dir().to_owned(),
            self.paths.data_dir().join("backups"),
        ] {
            if !dir.exists() {
                continue;
            }
            for f in fs::read_dir(dir).unwrap() {
                let path = f.unwrap().path();
                if path.is_file() {
                    assert_private_file(&path).unwrap();
                    if path == self.paths.data_dir().join("secrets.json") {
                        continue;
                    }
                    assert!(!fs::read_to_string(&path).unwrap().contains("SYNTHETIC"));
                }
            }
        }
    }
}

#[test]
fn lifecycle_preserves_siblings_and_detects_removal_before_clean_rollback() {
    for indent in ["  ", "    ", "\t"] {
        let f = Fixture::new();
        f.configure("command='fixture'\nargs=['--verbose']");
        f.run(&["init"], 0);
        let mut original = json!({"projects":{"fixture":{"unknown":true}}});
        for i in 0..72 {
            original[format!("setting{i}")] = json!([i, "x", null]);
        }
        original["mcpServers"] = json!({"unmanaged":{"command":"external","env":{"KEY":"SYNTHETIC_ENV"},"args":["--api-key","SYNTHETIC_ARG","postgres://user:SYNTHETIC_DSN@db/test"],"headers":{"Authorization":"SYNTHETIC_HEADER"},"url":"https://example.invalid/?a=SYNTHETIC_QUERY"}});
        assert_eq!(original.as_object().unwrap().len(), 74);
        let raw = format!("{original:#}")
            .lines()
            .map(|line| {
                let spaces = line.len() - line.trim_start().len();
                format!("{}{}\n", indent.repeat(spaces / 2), line.trim_start())
            })
            .collect::<String>();
        hub_core::fs::CasFileWriter::default()
            .update(&f.target, |_| Ok(raw.as_bytes().to_vec()))
            .unwrap();
        let diff = f.run(&["sync", "--dry-run"], 2);
        assert!(diff.contains("@@") && diff.contains("<REDACTED>"));
        assert_eq!(fs::read_to_string(&f.target).unwrap(), raw);
        assert!(!f.paths.data_dir().join("state.json").exists());
        assert!(f.run(&["sync"], 0).contains("Restart Needed"));
        assert_private_file(&f.target).unwrap();
        assert!(fs::read_to_string(&f.target)
            .unwrap()
            .starts_with(&format!("{{\n{indent}\"projects\"")));
        let clean = f.document();
        let mut synced = clean.clone();
        assert_eq!(synced["mcpServers"]["demo"]["command"], "fixture");
        synced["mcpServers"]
            .as_object_mut()
            .unwrap()
            .shift_remove("demo");
        assert_eq!(synced.to_string(), original.to_string());
        f.run(&["status"], 0);
        let status: Value = serde_json::from_str(&f.run(&["status", "--json"], 0)).unwrap();
        assert_eq!(
            status["preview"]["mcpServers"]["unmanaged"]["env"]["KEY"],
            "<REDACTED>"
        );
        f.run(&["sync", "--dry-run"], 0);
        f.seed(&synced);
        assert!(f
            .run(&["status", "--json"], 2)
            .contains("REMOVED_BY_HARNESS_APP"));
        f.seed(&clean);
        f.run(&["rollback"], 0);
        assert_eq!(f.document().to_string(), original.to_string());
        f.run(&["rollback", "--prune"], 0);
        f.check_storage();
    }
}

#[test]
fn collision_choices_are_case_insensitive_and_persist() {
    for choice in ["takeover", "rename:alternate", "exclude"] {
        let f = Fixture::new();
        f.configure("command='new'");
        let old = json!({"mcpServers":{"DeMo":{"command":"old"}}});
        f.seed(&old);
        for args in [&["sync"][..], &["sync", "--dry-run"]] {
            assert!(f.run(args, 2).contains("FIRST_SYNC_COLLISION"));
            assert_eq!(f.document(), old);
        }
        f.run(&["sync", "--collision", &format!("DEMO={choice}")], 0);
        f.run(&["sync", "--dry-run"], 0);
        f.run(&["status"], 0);
        let doc = f.document();
        match choice {
            "takeover" => assert_eq!(doc["mcpServers"]["DeMo"]["command"], "new"),
            "rename:alternate" => {
                assert_eq!(doc["mcpServers"]["DeMo"]["command"], "old");
                assert_eq!(doc["mcpServers"]["alternate"]["command"], "new");
            }
            _ => assert_eq!(doc, old),
        }
        f.run(&["rollback"], 0);
        assert_eq!(f.document(), old);
    }
}

#[test]
fn unextractable_takeover_is_refused_before_any_write() {
    for entry in [
        json!({"command":"test","env":{"KEY":"SYNTHETIC_ENV"},"args":["--token","SYNTHETIC_ARG"]}),
        json!({"url":"https://example.invalid/?a=SYNTHETIC_QUERY","headers":{"X":"SYNTHETIC_HEADER"}}),
        json!({"url":"https://user:SYNTHETIC_PASSWORD@example.invalid"}),
        json!({"url":"https://example.invalid/?q=SYNTHETIC_QUERY"}),
        json!({"command":"test","args":["--token","SYNTHETIC_ARG"]}),
        json!({"command":"test","args":["--token=first\nSYNTHETIC_ARG"]}),
    ] {
        let f = Fixture::new();
        f.configure("command='new'");
        let old = json!({"mcpServers":{"demo":entry}});
        f.seed(&old);
        assert!(f
            .run(&["sync", "--collision", "demo=takeover"], 1)
            .contains("secret"));
        f.run(&["status", "--json"], 2);
        assert_eq!(f.document(), old);
        assert!(!f.paths.data_dir().join("backups").exists());
        f.check_storage();
    }
}

#[test]
fn malformed_target_and_overlapping_roots_are_untouched() {
    let f = Fixture::new();
    f.run(
        &["init", "--data-dir", f.paths.config_dir().to_str().unwrap()],
        1,
    );
    assert!(!f.paths.config_dir().exists());
    f.configure("command='new'");
    for raw in [
        "[]",
        "null",
        "{",
        "{\"mcpServers\":null}",
        "{\"mcpServers\":[]}",
    ] {
        fs::write(&f.target, raw).unwrap();
        assert!(f.run(&["sync"], 1).contains("UnsupportedTargetShape"));
        assert_eq!(fs::read_to_string(&f.target).unwrap(), raw);
        assert!(!f.paths.data_dir().join("state.json").exists());
        assert!(!f.paths.data_dir().join("backups").exists());
    }
}

#[test]
fn update_removal_and_explicit_rollback_respect_newer_ownership() {
    let f = Fixture::new();
    f.configure("command='initial'");
    f.run(&["sync"], 0);
    let ledger: Value =
        serde_json::from_slice(&fs::read(f.paths.data_dir().join("state.json")).unwrap()).unwrap();
    let first = ledger["active"][0].as_str().unwrap();
    f.configure("command='second'");
    f.run(&["sync"], 0);
    f.run(&["rollback", "--tx", first], 1);
    assert_eq!(f.document()["mcpServers"]["demo"]["command"], "second");
    fs::write(f.paths.config_dir().join("mcp.toml"), "schema_version=1").unwrap();
    f.run(&["sync"], 0);
    assert_eq!(f.document()["mcpServers"], json!({}));
    for command in ["second", "initial"] {
        f.run(&["rollback"], 0);
        assert_eq!(f.document()["mcpServers"]["demo"]["command"], command);
    }
    f.run(&["rollback", "--tx", first], 0);
    assert_eq!(f.document()["mcpServers"], json!({}));
    f.check_storage();
}

#[test]
fn managed_credentials_and_external_secret_drift_never_enter_journals() {
    let f = Fixture::new();
    f.configure("command='test'\nargs=['--token','SYNTHETIC_ARG']\nenv={KEY='SYNTHETIC_ENV'}");
    assert!(f.run(&["sync", "--dry-run"], 2).contains("<REDACTED>"));
    f.run(&["sync"], 1);
    assert!(!f.target.exists());
    f.configure("command='test'");
    f.run(&["sync"], 0);
    let modified = json!({"mcpServers":{"demo":{"command":"test","env":{"A":"SYNTHETIC_DRIFT"}}}});
    f.seed(&modified);
    f.run(&["status", "--json"], 2);
    f.run(&["sync"], 1);
    f.run(&["rollback"], 1);
    assert_eq!(f.document(), modified);
    f.check_storage();
}

#[test]
fn automatic_retention_and_manual_age_prune() {
    let f = Fixture::new();
    f.run(&["init"], 0);
    for i in 0..21 {
        fs::write(
            f.paths.config_dir().join("mcp.toml"),
            format!("schema_version=1\n[servers.demo]\ncommand='test-{i}'"),
        )
        .unwrap();
        f.run(&["sync"], 0);
    }
    let dir = f.paths.data_dir().join("backups");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 20);
    let file = fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(31 * 86400))
        .unwrap();
    f.run(&["rollback", "--prune"], 0);
    assert!(!file.exists());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 19);
}

#[test]
fn disabled_harness_does_not_read_or_patch_target() {
    let f = Fixture::new();
    f.configure("command='test'");
    fs::write(
        f.paths.config_dir().join("hub.toml"),
        "schema_version=1\nenabled_harnesses=['codex']",
    )
    .unwrap();
    fs::write(&f.target, "[]").unwrap();
    f.run(&["sync"], 0);
    f.run(&["status", "--json"], 0);
    assert_eq!(fs::read_to_string(&f.target).unwrap(), "[]");
}

#[cfg(unix)]
#[test]
fn version_gate_runs_only_version_and_never_starts_a_server() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    f.configure("command='test'");
    let bin = f.home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let claude = bin.join("claude");
    fs::write(
        &claude,
        "#!/bin/sh\necho \"$*\" >> invocation\necho '0.1.0 (Claude Code)'\n",
    )
    .unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(f.run(&["sync"], 1).contains("version"));
    assert_eq!(
        fs::read_to_string(f.home.path().join("invocation")).unwrap(),
        "--version\n"
    );
    assert!(!f.target.exists());
    assert!(!f.paths.data_dir().join("backups").exists());
}

#[cfg(unix)]
#[test]
fn symlinks_into_agenthub_storage_are_refused() {
    let f = Fixture::new();
    f.configure("command='test'");
    for dir in [f.paths.data_dir(), f.paths.config_dir()] {
        let target = dir.join("decoy.json");
        fs::write(&target, "{}").unwrap();
        std::os::unix::fs::symlink(&target, &f.target).unwrap();
        f.run(&["sync"], 1);
        assert_eq!(fs::read_to_string(&target).unwrap(), "{}");
        fs::remove_file(&f.target).unwrap();
    }
}

#[test]
fn r1_sensitive_assignments_and_url_segments_are_never_exported() {
    for (key, prefix) in [
        ("args", concat!("API_", "KEY=")),
        ("url", concat!("https://example.invalid/a/", "sk", "-")),
    ] {
        let entry = |label: &str| {
            let value = format!("{prefix}{label}");
            if key == "args" {
                json!({"command":"env","args":[value,"fixture"]})
            } else {
                json!({"type":"http","url":value})
            }
        };
        let f = Fixture::new();
        f.configure("command='new'");
        for (label, args, code) in [
            ("SYNTHETIC_1", &["status", "--json"][..], 2),
            (
                "SYNTHETIC_2",
                &["sync", "--dry-run", "--collision", "demo=takeover"],
                2,
            ),
            ("SYNTHETIC_3", &["sync", "--collision", "demo=takeover"], 1),
        ] {
            let old = json!({"mcpServers":{"demo":entry(label)}});
            f.seed(&old);
            let before = fs::read(&f.target).unwrap();
            f.run(args, code);
            assert_eq!(fs::read(&f.target).unwrap(), before);
            f.check_storage();
        }
        let forward = Fixture::new();
        let value = format!("{prefix}SYNTHETIC_4");
        forward.configure(&if key == "args" {
            format!("command='env'\nargs=['{value}','fixture']")
        } else {
            format!("url='{value}'")
        });
        forward.run(&["status", "--json"], 2);
        forward.run(&["sync", "--dry-run"], 2);
        forward.run(&["sync"], 1);
        assert!(!forward.target.exists());
        forward.configure("command='safe'");
        forward.check_storage();
    }
}

#[test]
fn r1_url_segment_and_assignment_mask_the_entire_value() {
    for arg in [
        concat!("https://example.invalid/", "sk", "-example.1"),
        concat!("API_", "TOKEN=example.2"),
    ] {
        let entry = json!({"args":[arg]});
        assert!(!hub_core::state::safe_entry(&entry));
        let masked = hub_core::redact::json(&entry).to_string();
        assert!(!masked.contains("example.1") && !masked.contains("example.2"));
        assert!(!masked.contains(".1") && !masked.contains(".2"));
    }
}

#[test]
fn r1_scoped_packages_are_allowed_but_opaque_arguments_are_refused() {
    let f = Fixture::new();
    let package = "@modelcontextprotocol/server-filesystem";
    f.configure(&format!("command='npx'\nargs=['{package}']"));
    f.run(&["sync"], 0);
    assert_eq!(f.document()["mcpServers"]["demo"]["args"][0], package);
    let before = fs::read(&f.target).unwrap();
    for arg in [
        "SYNTHETIC_opaque_argument_123",
        "--pSYNTHETIC_6",
        "@scope/SYNTHETIC_opaque_argument_123",
        concat!("sk", "-SYNTHETIC_5"),
    ] {
        f.configure(&format!("command='npx'\nargs=['{package}','{arg}']"));
        f.run(&["sync"], 1);
        assert_eq!(fs::read(&f.target).unwrap(), before);
    }
    f.configure("command='safe'");
    f.check_storage();
}

#[test]
fn r1_rollback_refuses_external_edits_after_creation_or_update() {
    for update in [false, true] {
        let f = Fixture::new();
        f.configure("command='first'");
        f.run(&["sync"], 0);
        if update {
            f.configure("command='second'");
            f.run(&["sync"], 0);
        }
        f.seed(&json!({"mcpServers":{"demo":{"command":"external"}}}));
        let before = fs::read(&f.target).unwrap();
        assert!(f.run(&["status"], 2).contains("MODIFIED_OUTSIDE_HUB"));
        f.run(&["rollback"], 1);
        assert_eq!(fs::read(&f.target).unwrap(), before);
    }
}

#[test]
fn r1_older_deletion_cannot_resurrect_a_reused_name() {
    let f = Fixture::new();
    let mut removals = vec![];
    for (name, command) in [("demo", "first"), ("Demo", "second")] {
        f.run(&["init"], 0);
        let config = f.paths.config_dir().join("mcp.toml");
        fs::write(
            &config,
            format!("schema_version=1\n[servers.{name}]\ncommand='{command}'"),
        )
        .unwrap();
        f.run(&["sync"], 0);
        fs::write(&config, "schema_version=1").unwrap();
        removals.push(
            f.run(&["sync"], 0)
                .lines()
                .find_map(|line| line.strip_prefix("Applied transaction "))
                .unwrap()
                .to_owned(),
        );
    }
    f.run(&["rollback", "--tx", &removals[0]], 1);
    assert_eq!(f.document()["mcpServers"], json!({}));
    f.run(&["rollback", "--tx", &removals[1]], 0);
    assert_eq!(f.document()["mcpServers"]["Demo"]["command"], "second");
}

#[test]
fn r1_disjoint_changes_can_still_be_rolled_back_out_of_order() {
    let f = Fixture::new();
    f.configure("command='first'");
    let output = f.run(&["sync"], 0);
    let tx = output
        .lines()
        .find_map(|line| line.strip_prefix("Applied transaction "))
        .unwrap();
    f.configure("command='first'\n[servers.other]\ncommand='second'");
    f.run(&["sync"], 0);
    f.run(&["rollback", "--tx", tx], 0);
    assert_eq!(
        f.document()["mcpServers"],
        json!({"other":{"command":"second"}})
    );
}

#[test]
fn r1_unmanaged_integer_survives_both_writes_exactly() {
    let f = Fixture::new();
    f.configure("command='managed'");
    let number = "18446744073709551617";
    hub_core::fs::CasFileWriter::default()
        .update(&f.target, |_| {
            Ok(format!(r#"{{"setting":{number}}}"#).into_bytes())
        })
        .unwrap();
    for command in ["sync", "rollback"] {
        f.run(&[command], 0);
        assert!(fs::read_to_string(&f.target)
            .unwrap()
            .contains(&format!(r#""setting": {number}"#)));
    }
}

#[test]
fn r1_case_only_replacement_requires_resolution_and_is_reversible() {
    for choice in ["takeover", "rename:alternate", "exclude"] {
        let f = Fixture::new();
        f.configure("command='managed'");
        f.run(&["sync"], 0);
        let external = json!({"mcpServers":{"Demo":{"command":"external"}}});
        f.seed(&external);
        for args in [&["status", "--json"][..], &["sync", "--dry-run"], &["sync"]] {
            assert!(f.run(args, 2).contains("FIRST_SYNC_COLLISION"));
            assert_eq!(f.document(), external);
        }
        f.run(&["sync", "--collision", &format!("demo={choice}")], 0);
        f.run(&["status"], 0);
        f.run(&["rollback"], 0);
        assert_eq!(f.document(), external);
        assert!(f.run(&["status"], 2).contains("FIRST_SYNC_COLLISION"));
    }
}

#[test]
fn r1_masked_names_remain_distinct_in_diffs_and_drift() {
    let f = Fixture::new();
    f.run(&["init"], 0);
    let (a, b) = ("a".repeat(24), "b".repeat(24));
    let set = |value: &str| {
        fs::write(f.paths.config_dir().join("mcp.toml"),
        format!("schema_version=1\n[servers.{a}]\ncommand='{value}'\n[servers.{b}]\ncommand='second'")).unwrap()
    };
    set("first");
    f.run(&["sync"], 0);
    set("revised");
    let diff = f.run(&["sync", "--dry-run"], 2);
    assert!(diff.contains("first") && diff.contains("revised"));
    f.seed(&json!({"mcpServers":{(a.clone()):{"command":"outside"},(b.clone()):{"command":"outside"}}}));
    let raw = f.run(&["status", "--json"], 2);
    assert!(!raw.contains(&a) && !raw.contains(&b));
    let report: Value = serde_json::from_str(&raw).unwrap();
    let drift = report["drift"].as_object().unwrap();
    assert_eq!(drift.len(), 2);
    for key in drift.keys() {
        assert_eq!(report["preview"]["mcpServers"][key]["command"], "outside");
        assert!(report["managed"].as_array().unwrap().contains(&json!(key)));
    }
}

#[test]
fn r1_clean_sync_sweeps_only_stale_private_siblings() {
    let f = Fixture::new();
    f.configure("command='managed'");
    f.run(&["sync"], 0);
    for dir in [
        f.target.parent().unwrap(),
        f.paths.data_dir(),
        &f.paths.data_dir().join("backups"),
    ] {
        let sibling = |n| dir.join(format!(".agenthub-tmp-{}-{n:016x}", std::process::id()));
        let (old, recent, unrelated) = (sibling(1), sibling(2), dir.join(".agenthub-tmp-other"));
        for path in [&old, &recent, &unrelated] {
            fs::write(path, "fixture").unwrap();
        }
        fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(7200))
            .unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&old, sibling(3)).unwrap();
        f.run(&["sync", "--dry-run"], 0);
        assert!(old.exists());
        f.run(&["sync"], 0);
        assert!(!old.exists());
        assert!(recent.exists() && unrelated.exists());
        #[cfg(unix)]
        assert!(sibling(3).is_symlink());
    }
}

fn ledger(f: &Fixture) -> Value {
    serde_json::from_slice(&fs::read(f.paths.data_dir().join("state.json")).unwrap()).unwrap()
}

#[cfg(unix)]
fn lose_first_sync(f: &Fixture) {
    use std::os::unix::fs::PermissionsExt;
    f.configure("command='fixture'");
    let bin = f.home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let probe = bin.join("claude");
    fs::write(
        &probe,
        r#"#!/bin/sh
umask 077
echo '{"mcpServers":{"demo":{"command":"fixture"}}}' > .claude.json
echo '2.0.0'
"#,
    )
    .unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(f.run(&["sync"], 1).contains("changing"));
    fs::remove_file(probe).unwrap();
}

#[cfg(unix)]
#[test]
fn r1_losing_cas_cannot_claim_an_equal_external_entry() {
    let f = Fixture::new();
    lose_first_sync(&f);
    let before = fs::read(&f.target).unwrap();
    for args in [&["status", "--json"][..], &["sync"]] {
        assert!(f.run(args, 2).contains("FIRST_SYNC_COLLISION"));
    }
    f.run(&["rollback"], 1);
    assert_eq!(fs::read(&f.target).unwrap(), before);
    assert!(ledger(&f)["pending"].is_null());
    assert_eq!(ledger(&f)["active"], json!([]));
    assert_private_file(&f.target).unwrap();
    f.check_storage();
}

fn interrupt_takeover(f: &Fixture, install: bool) -> String {
    use hub_adapters::{ClaudeAdapter, HarnessAdapter};
    use hub_core::{
        planner::Resolution,
        state::{Entries, Journal, Store},
    };
    f.configure("command='new'\n[servers.other]\ncommand='new'");
    f.seed(&json!({"mcpServers":{"demo":{"command":"old"},"other":{"command":"old"}}}));
    let entries: Entries = serde_json::from_value(f.document()["mcpServers"].clone()).unwrap();
    let mut store = Store::open(&f.paths).unwrap();
    let plan = ClaudeAdapter
        .plan(
            ClaudeAdapter.target_path(&f.paths).unwrap(),
            &entries,
            &Default::default(),
            entries
                .keys()
                .map(|key| (key.clone(), json!({"command":"new"})))
                .collect(),
            &entries
                .keys()
                .map(|key| (key.clone(), Resolution::Takeover))
                .collect(),
        )
        .unwrap();
    let journal = Journal::new(vec![plan.patch]).unwrap();
    store.record(&journal).unwrap();
    let patch = &journal.files[0];
    store.begin(&journal.tx_id, false, patch, &[]).unwrap();
    if install {
        ClaudeAdapter.apply(&f.paths, store.lock(), patch).unwrap();
    }
    journal.tx_id
}

#[test]
fn r1_mixed_takeover_preserves_pending_and_inverse_across_reopens() {
    let f = Fixture::new();
    let tx = interrupt_takeover(&f, true);
    let mut doc = f.document();
    doc["mcpServers"]["demo"]["command"] = "external".into();
    f.seed(&doc);
    let before = fs::read(&f.target).unwrap();
    for args in [&["status"][..], &["sync"], &["rollback"]] {
        assert!(f.run(args, 1).contains("recover"));
        assert_eq!(ledger(&f)["pending"]["tx_id"], tx);
        assert_eq!(ledger(&f)["active"], json!([]));
        assert_eq!(fs::read(&f.target).unwrap(), before);
    }
    assert_private_file(&f.target).unwrap();
    f.check_storage();
    f.run(
        &["rollback", "--tx", "different", "--recover", "applied"],
        1,
    );
    assert_eq!(ledger(&f)["pending"]["tx_id"], tx);
    f.run(&["rollback", "--tx", &tx, "--recover", "applied"], 0);
    assert_eq!(ledger(&f)["active"], json!([tx]));
    f.run(&["rollback"], 1);
    assert_eq!(fs::read(&f.target).unwrap(), before);
    doc["mcpServers"]["demo"]["command"] = "new".into();
    f.seed(&doc);
    f.run(&["rollback"], 0);
    for key in ["demo", "other"] {
        assert_eq!(f.document()["mcpServers"][key]["command"], "old");
    }
}

fn full_window(f: &Fixture) -> Value {
    f.run(&["init"], 0);
    for i in 0..20 {
        fs::write(
            f.paths.config_dir().join("mcp.toml"),
            format!("schema_version=1\n[servers.base]\ncommand='fixture-{i}'"),
        )
        .unwrap();
        f.run(&["sync"], 0);
    }
    ledger(f)["active"].clone()
}

#[cfg(unix)]
#[test]
fn r1_failed_cas_does_not_consume_the_rollback_window() {
    let f = Fixture::new();
    let ids = full_window(&f);
    lose_first_sync(&f);
    f.run(&["rollback", "--prune"], 0);
    assert_eq!(ledger(&f)["active"], ids);
    assert_eq!(
        fs::read_dir(f.paths.data_dir().join("backups"))
            .unwrap()
            .count(),
        20
    );
}

#[test]
fn r1_ambiguous_recovery_does_not_consume_the_rollback_window() {
    let f = Fixture::new();
    let ids = full_window(&f);
    let tx = interrupt_takeover(&f, false);
    let mut doc = f.document();
    doc["mcpServers"]["demo"]["command"] = "external".into();
    f.seed(&doc);
    f.run(&["sync"], 1);
    f.run(&["rollback", "--prune"], 1);
    assert_eq!(ledger(&f)["active"], ids);
    assert_eq!(
        fs::read_dir(f.paths.data_dir().join("backups"))
            .unwrap()
            .count(),
        21
    );
    f.run(&["rollback", "--tx", &tx, "--recover", "aborted"], 0);
    f.run(&["rollback", "--prune"], 0);
    assert_eq!(ledger(&f)["active"], ids);
    assert_eq!(
        fs::read_dir(f.paths.data_dir().join("backups"))
            .unwrap()
            .count(),
        20
    );
}

#[test]
fn r1_interrupted_first_write_cannot_prove_ownership_from_equality() {
    use hub_adapters::{ClaudeAdapter, HarnessAdapter};
    use hub_core::state::{Journal, Store};
    let f = Fixture::new();
    f.configure("command='fixture'");
    let mut store = Store::open(&f.paths).unwrap();
    let plan = ClaudeAdapter
        .plan(
            ClaudeAdapter.target_path(&f.paths).unwrap(),
            &Default::default(),
            &Default::default(),
            [("demo".into(), json!({"command":"fixture"}))].into(),
            &Default::default(),
        )
        .unwrap();
    let journal = Journal::new(vec![plan.patch]).unwrap();
    store.record(&journal).unwrap();
    store
        .begin(&journal.tx_id, false, &journal.files[0], &[])
        .unwrap();
    drop(store);
    f.seed(&json!({"mcpServers":{"demo":{"command":"fixture"}}}));
    for args in [&["status"][..], &["sync"], &["rollback"]] {
        assert!(f.run(args, 1).contains("recover"));
        assert_eq!(ledger(&f)["pending"]["tx_id"], journal.tx_id);
    }
    f.run(
        &["rollback", "--tx", &journal.tx_id, "--recover", "aborted"],
        0,
    );
    assert!(f.run(&["status"], 2).contains("FIRST_SYNC_COLLISION"));
}

#[test]
fn r1_preimage_recovery_keeps_all_twenty_installed_transactions() {
    use hub_adapters::{ClaudeAdapter, HarnessAdapter};
    use hub_core::state::{Journal, Store};
    let f = Fixture::new();
    let ids = full_window(&f);
    let mut store = Store::open(&f.paths).unwrap();
    let path = ClaudeAdapter.target_path(&f.paths).unwrap();
    let entries = ClaudeAdapter
        .read_entries(Some(&fs::read(&f.target).unwrap()))
        .unwrap();
    let plan = ClaudeAdapter
        .plan(
            path.clone(),
            &entries,
            &store.ledger.targets[&path],
            [("base".into(), json!({"command":"planned"}))].into(),
            &Default::default(),
        )
        .unwrap();
    let journal = Journal::new(vec![plan.patch]).unwrap();
    store.record(&journal).unwrap();
    store
        .begin(&journal.tx_id, false, &journal.files[0], &[])
        .unwrap();
    drop(store);
    f.run(&["sync"], 0);
    assert_eq!(ledger(&f)["active"], ids);
    assert_eq!(
        fs::read_dir(f.paths.data_dir().join("backups"))
            .unwrap()
            .count(),
        20
    );
}

#[test]
fn target_identity_survives_creation_and_canonical_home_spelling() {
    use hub_adapters::{ClaudeAdapter, HarnessAdapter};
    let f = Fixture::new();
    f.configure("command='fixture'");
    f.run(&["sync"], 0);
    let root = f.home.path().canonicalize().unwrap();
    let paths = HostPaths::resolve(&HostEnv::isolated(&root)).unwrap();
    let resolved = ClaudeAdapter.target_path(&paths).unwrap();
    assert_eq!(resolved, f.target.canonicalize().unwrap());
    let store = hub_core::state::Store::open(&paths).unwrap();
    assert!(store.ledger.targets.contains_key(&resolved));
    assert_eq!(
        store.journal(&store.ledger.active[0]).unwrap().files[0].path,
        resolved
    );
    drop(store);
    f.run(&["rollback"], 0);
}

#[cfg(unix)]
#[test]
fn sweep_never_removes_the_resolved_harness_itself() {
    let f = Fixture::new();
    f.configure("command='managed'");
    let file = f.home.path().join(".agenthub-tmp-12-0000000000000001");
    fs::write(&file, "{}").unwrap();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    std::os::unix::fs::symlink(&file, &f.target).unwrap();
    f.run(&["sync"], 1);
    assert_eq!(fs::read(&file).unwrap(), b"{}");
}

#[test]
fn reserved_number_objects_are_never_rewritten_as_numbers() {
    let f = Fixture::new();
    f.configure("command='managed'");
    for raw in [
        r#"{"setting":{"$serde_json::private::Number":"123"}}"#,
        r#"{"setting":[{  "\u0024serde_json::private::Number":"123"}]}"#,
    ] {
        hub_core::fs::CasFileWriter::default()
            .update(&f.target, |_| Ok(raw.as_bytes().to_vec()))
            .unwrap();
        assert!(f.run(&["sync"], 1).contains("UnsupportedTargetShape"));
        assert_eq!(fs::read_to_string(&f.target).unwrap(), raw);
        assert!(!f.paths.data_dir().join("state.json").exists());
    }
}

#[path = "workflow/codex.rs"]
mod codex;
#[path = "workflow/r2.rs"]
mod round_two;

#[path = "workflow/antigravity.rs"]
mod antigravity;

#[path = "workflow/registry.rs"]
mod registry;

#[path = "workflow/journal_limits.rs"]
mod journal_limits;
#[path = "workflow/skills.rs"]
mod skills;

#[test]
fn takeover_backs_up_plain_maps_and_prunes_only_expired_keys() {
    use hub_secrets::{FileSecretStore, SecretStore, SecretValue};
    let f = Fixture::new();
    f.configure("command='new'");
    let old = json!({"mcpServers":{"demo":{"command":"old","env":{"KEY":"SYNTHETIC_ENV"},"headers":{"X":"SYNTHETIC_HEADER"}}}});
    f.seed(&old);
    let args = ["sync", "--collision", "demo=takeover"];
    f.run(&["sync", "--dry-run", "--collision", "demo=takeover"], 2);
    assert!(!f.paths.data_dir().join("secrets.json").exists());
    let active = "secret://demo/KEY";
    FileSecretStore::open(&f.paths)
        .unwrap()
        .set(active, SecretValue::new("SYNTHETIC_ACTIVE").unwrap())
        .unwrap();
    f.run(&args, 0);
    let dir = f.paths.data_dir().join("backups");
    let file = fs::read_dir(dir).unwrap().next().unwrap().unwrap().path();
    let journal: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let tx = journal["tx_id"].as_str().unwrap();
    let refs = journal["files"][0]["edits"]["demo"]["secret_refs"]
        .as_array()
        .unwrap();
    assert_eq!(refs.len(), 2);
    for (key, expected) in [("KEY", "SYNTHETIC_ENV"), ("X", "SYNTHETIC_HEADER")] {
        let uri = format!("secret://backup/{tx}/claude/demo/{key}");
        assert!(refs.contains(&json!(uri)));
        let value = FileSecretStore::open(&f.paths).unwrap().get(&uri).unwrap();
        assert_eq!(value.expose(), expected.as_bytes());
    }
    assert_eq!(f.document()["mcpServers"]["demo"]["command"], "new");
    f.check_storage();
    f.run(&["rollback"], 0);
    let restored = f.document();
    assert_eq!(
        restored["mcpServers"]["demo"]["env"]["KEY"],
        "<SET_IN_MCP_CONFIG>"
    );
    assert!(!restored.to_string().contains("SYNTHETIC"));
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(31 * 86400))
        .unwrap();
    f.run(&["rollback", "--prune"], 0);
    assert!(!file.exists());
    assert_eq!(
        FileSecretStore::open(&f.paths).unwrap().list().unwrap(),
        [active]
    );
    f.check_storage();
}

#[test]
fn insecure_takeover_cannot_change_target_or_create_journal() {
    let f = Fixture::new();
    f.configure("command='new'");
    let old = json!({"mcpServers":{"demo":{"command":"old","env":{"KEY":"SYNTHETIC_ENV"}}}});
    f.seed(&old);
    let file = f.paths.data_dir().join("secrets.json");
    fs::write(&file, "{}").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    }
    assert!(f
        .run(&["sync", "--collision", "demo=takeover"], 1)
        .contains("InsecureSecretStorePermissions"));
    assert_eq!(f.document(), old);
    assert_eq!(fs::read(&file).unwrap(), b"{}");
    for name in ["backups", "state.json", "applied-mcp.json"] {
        assert!(!f.paths.data_dir().join(name).exists());
    }
}

#[test]
fn snapshot_tracks_aliases_uri_only_edits_and_rollback_without_live_config() {
    use hub_secrets::{FileSecretStore, SecretStore, SecretValue};
    let f = Fixture::new();
    let body = "command='tool'\nargs=['--verbose']\ncwd='work'\nenv={MODE='test'}\nsecret_env={TOKEN='secret://demo/KEY'}\n[servers.remote]\nurl='https://example.invalid/mcp'\nheaders={Accept='application/json'}\nsecret_headers={Authorization='env://EXAMPLE_TOKEN'}\n[servers.inactive]\nenabled=false\ncommand='skip'";
    f.configure(body);
    FileSecretStore::open(&f.paths)
        .unwrap()
        .set(
            "secret://demo/KEY",
            SecretValue::new("SYNTHETIC_ACTIVE").unwrap(),
        )
        .unwrap();
    let path = f.paths.data_dir().join("applied-mcp.json");
    let read = || serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap();
    f.run(&["sync", "--dry-run"], 2);
    assert!(!path.exists());
    f.run(&["sync", "--collision", "demo=rename:alias"], 0);
    let first = read();
    assert_eq!(first["schema_version"], 1);
    assert_eq!(first["canonical_config_dir"], json!(f.paths.config_dir()));
    assert_eq!(first["canonical_data_dir"], json!(f.paths.data_dir()));
    let servers = &first["servers"];
    assert_eq!(servers.as_object().unwrap().len(), 2);
    assert_eq!(servers["alias"]["command"], "tool");
    assert_eq!(servers["alias"]["args"], json!(["--verbose"]));
    assert_eq!(servers["alias"]["cwd"], "work");
    assert_eq!(servers["alias"]["env"]["MODE"], "test");
    assert_eq!(servers["alias"]["secret_env"]["TOKEN"], "secret://demo/KEY");
    assert_eq!(servers["remote"]["headers"]["Accept"], "application/json");
    assert_eq!(
        servers["remote"]["secret_headers"]["Authorization"],
        "env://EXAMPLE_TOKEN"
    );
    assert!(!f.document().to_string().contains("secret://"));
    f.run(&["sync", "--dry-run"], 0);
    f.configure(&body.replace("secret://demo/KEY", "env://OTHER"));
    f.run(&["sync", "--dry-run"], 2);
    assert_eq!(read(), first);
    f.run(&["sync"], 0);
    assert_eq!(
        read()["servers"]["alias"]["secret_env"]["TOKEN"],
        "env://OTHER"
    );
    f.configure("command='staged'");
    f.run(&["rollback"], 0);
    assert_eq!(read(), first);
    f.run(&["rollback"], 0);
    assert_eq!(read()["servers"], json!({}));
    f.check_storage();
}

#[cfg(unix)]
#[test]
fn redirected_secrets_or_snapshot_block_sync_before_mutations() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    f.configure("command='new'");
    for name in ["secrets.json", "applied-mcp.json"] {
        let leaf = f.paths.data_dir().join(name);
        for destination in [
            f.paths.config_dir().join("bad"),
            f.home.path().join("outside"),
        ] {
            symlink(&destination, &leaf).unwrap();
            assert!(f.run(&["sync"], 1).contains("overlap"));
            assert!(!destination.exists());
            assert!(!f.target.exists());
            assert!(!f.paths.data_dir().join("state.json").exists());
            fs::remove_file(&leaf).unwrap();
        }
    }
}

#[test]
fn secret_commands_accept_only_stdin_and_print_only_sorted_references() {
    use hub_secrets::{FileSecretStore, SecretStore};
    let f = Fixture::new();
    let set = ["secret", "set", "demo/key"];
    assert_eq!(
        f.with_stdin(&set, 0, b" SYNTHETIC_ACTIVE \r\n"),
        "secret://demo/key\n"
    );
    assert_eq!(
        FileSecretStore::open(&f.paths)
            .unwrap()
            .get("secret://demo/key")
            .unwrap()
            .expose(),
        b" SYNTHETIC_ACTIVE "
    );
    f.with_stdin(&["secret", "set", "a/KEY"], 0, b"SYNTHETIC_OTHER");
    assert_eq!(
        f.run(&["secret", "list"], 0),
        "secret://a/KEY\nsecret://demo/key\n"
    );
    f.run(&["secret", "set", "a/KEY", "SYNTHETIC_ARG"], 2);
    f.run(&["secret", "set", "a/KEY", "--value=SYNTHETIC_FLAG"], 2);
    f.run(&["secret", "set", "backup/t/claude/demo/key"], 1);
    f.with_stdin(&set, 1, b"\n");
    assert_eq!(
        f.run(&["secret", "delete", "demo/key"], 0),
        "secret://demo/key\n"
    );
    assert_eq!(f.run(&["secret", "list"], 0), "secret://a/KEY\n");
    f.run(&["secret", "delete", "a/KEY"], 0);
    assert!(f.run(&["secret", "list"], 0).is_empty());
    assert!(!f.paths.config_dir().exists());
    f.check_storage();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = f.paths.data_dir().join("secrets.json");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        for args in [
            &set[..],
            &["secret", "list"],
            &["secret", "delete", "a/KEY"],
        ] {
            let input: &[u8] = if args[1] == "set" {
                b"SYNTHETIC_TEST"
            } else {
                b""
            };
            assert!(f
                .with_stdin(args, 1, input)
                .contains("InsecureSecretStorePermissions"));
        }
    }
}

#[cfg(unix)]
#[test]
fn overlap_blocks_secret_set_and_sync_without_creating_files() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    f.paths.create_config_dir().unwrap();
    let link = f.home.path().join("linked");
    symlink(f.paths.config_dir(), &link).unwrap();
    for data in [
        f.paths.config_dir().to_owned(),
        f.paths.config_dir().join("a"),
        link.clone(),
        link.join("a/b"),
    ] {
        let path = data.to_str().unwrap();
        assert!(f
            .with_stdin(
                &["--data-dir", path, "secret", "set", "demo/key"],
                1,
                b"SYNTHETIC_TEST"
            )
            .contains("overlap"));
        assert!(f.run(&["--data-dir", path, "sync"], 1).contains("overlap"));
    }
    assert_eq!(fs::read_dir(f.paths.config_dir()).unwrap().count(), 0);
}

#[test]
fn r1_rejects_keyword_dsn_before_persistence() {
    for body in [
        "command='tool'\nenv={DSN='host=db user=app password=SYNTHETIC'}",
        "command='tool'\nenv={DSN='host=db;PwD = SYNTHETIC'}",
        "url='https://example.invalid'\nheaders={X='api_token=SYNTHETIC'}",
    ] {
        let f = Fixture::new();
        f.configure(body);
        assert!(f.run(&["sync"], 1).contains("secret references"));
        assert!(!f.target.exists());
        for name in ["state.json", "applied-mcp.json", "backups", "secrets.json"] {
            assert!(!f.paths.data_dir().join(name).exists());
        }
    }
}

#[test]
fn r1_missing_snapshot_cannot_reconstruct_managed_bindings() {
    let f = Fixture::new();
    let first = "command='tool'\nsecret_env={KEY='secret://demo/KEY'}\n[servers.remote]\nurl='https://example.invalid/mcp'\nsecret_headers={Authorization='env://EXAMPLE_TOKEN'}";
    f.configure(first);
    f.run(&["sync"], 0);
    f.configure(&format!("{first}\n[servers.second]\ncommand='second'"));
    f.run(&["sync"], 0);
    let file = f.paths.data_dir().join("applied-mcp.json");
    fs::remove_file(&file).unwrap();
    f.configure("command='staged'");
    let state = f.paths.data_dir().join("state.json");
    let ledger = fs::read(&state).unwrap();
    let target = fs::read(&f.target).unwrap();
    f.run(&["rollback"], 1);
    assert_eq!(fs::read(state).unwrap(), ledger);
    assert_eq!(fs::read(&f.target).unwrap(), target);
    assert!(!file.exists());
}

#[test]
fn r1_interrupted_backup_preparation_is_recovered_under_lock() {
    use hub_core::state::{Journal, Store};
    use hub_secrets::{FileSecretStore, SecretStore, SecretValue};
    let f = Fixture::new();
    let active = "secret://demo/KEY";
    let valid = "secret://backup/kept/claude/demo/KEY";
    let orphan = "secret://backup/interrupted/claude/demo/KEY";
    {
        let mut store = Store::open(&f.paths).unwrap();
        let mut journal = Journal::new(vec![]).unwrap();
        journal.tx_id = "kept".into();
        store.record(&journal).unwrap();
        store.ledger.active.push(journal.tx_id);
        store.save().unwrap();
        store.prepare_backups("interrupted").unwrap();
        // Drop the lock immediately after the batch, before record().
        let mut secrets = FileSecretStore::under_lock(&f.paths, store.lock());
        for key in [active, valid, orphan] {
            secrets
                .set(key, SecretValue::new("SYNTHETIC").unwrap())
                .unwrap();
        }
    }
    f.run(&["rollback", "--prune"], 0);
    {
        let store = Store::open(&f.paths).unwrap();
        assert!(store.journal("kept").is_ok());
        let secrets = FileSecretStore::under_lock(&f.paths, store.lock());
        assert_eq!(secrets.list().unwrap(), [valid, active]);
    }
    f.check_storage();
}

#[test]
fn r2_retry_cleans_retired_prefix_after_independent_journal_removal() {
    use hub_core::{
        state::{Retention, Store},
        Error,
    };
    use hub_secrets::{FileSecretStore, SecretStore, SecretValue};
    let f = Fixture::new();
    f.configure("command='new'");
    f.seed(&json!({"mcpServers":{"demo":{"command":"old","env":{"KEY":"SYNTHETIC_OLD"}}}}));
    f.run(&["sync", "--collision", "demo=takeover"], 0);
    let active = "secret://demo/KEY";
    let mut store = Store::open(&f.paths).unwrap();
    let tx = store.ledger.active[0].clone();
    let backup = format!("secret://backup/{tx}/claude/demo/KEY");
    FileSecretStore::under_lock(&f.paths, store.lock())
        .set(active, SecretValue::new("SYNTHETIC_ACTIVE").unwrap())
        .unwrap();
    let expire_all = Retention {
        count: 0,
        ..Retention::default()
    };
    let result = store.prune(expire_all, |_, _| Err(Error::InvalidSecretStore));
    assert!(matches!(result, Err(Error::InvalidSecretStore)));
    drop(store);

    let dir = f.paths.data_dir().join("backups");
    fs::remove_file(dir.join(format!("{tx}.journal.json"))).unwrap();
    assert!(dir.is_dir());
    let mut reopened = Store::open(&f.paths).unwrap();
    assert!(reopened.ledger.retiring.contains(&tx));
    assert!(FileSecretStore::under_lock(&f.paths, reopened.lock())
        .get(&backup)
        .is_ok());
    // Failure must still be retryable when there is no journal to enumerate.
    let result = reopened.prune(Retention::default(), |_, id| {
        assert_eq!(id, tx);
        Err(Error::InvalidSecretStore)
    });
    assert!(
        matches!(result, Err(Error::InvalidSecretStore)),
        "missing journal skipped prefix cleanup"
    );
    drop(reopened);
    assert!(Store::open(&f.paths).unwrap().ledger.retiring.contains(&tx));

    f.run(&["rollback", "--prune"], 0);
    {
        let store = Store::open(&f.paths).unwrap();
        assert!(store.ledger.retiring.is_empty());
        let secrets = FileSecretStore::under_lock(&f.paths, store.lock());
        assert_eq!(secrets.list().unwrap(), [active]);
        assert_eq!(secrets.get(active).unwrap().expose(), b"SYNTHETIC_ACTIVE");
    }
    f.check_storage();
}

fn interrupt_secret_sync(f: &Fixture) -> String {
    use hub_adapters::{ClaudeAdapter, HarnessAdapter};
    use hub_core::state::{AppliedSnapshot, Entries, Journal, RuntimeSpec, Store};
    f.configure("command='tool'\nsecret_env={KEY='secret://demo/KEY'}");
    let mut store = Store::open(&f.paths).unwrap();
    // PR 5 requires explicit confirmation of a first claim. Model an
    // already-owned server whose old transaction has aged out of retention.
    let old = json!({"command":"prior"});
    f.seed(&json!({"mcpServers":{"demo":old}}));
    let path = ClaudeAdapter.target_path(&f.paths).unwrap();
    let owner = store.ledger.targets.entry(path.clone()).or_default();
    owner.harness = Some(ClaudeAdapter.id());
    owner.keys.insert(
        "demo".into(),
        hub_core::state::Owner {
            alias_source: None,
            sha256: ClaudeAdapter.canonical_hash(&old),
            last_tx: "prior".into(),
        },
    );
    let mut entry = json!({"command":"tool","secret_env":{"KEY":"secret://demo/KEY"}});
    let mut snapshot = AppliedSnapshot::empty(&f.paths);
    snapshot
        .servers
        .insert("demo".into(), RuntimeSpec::from_entry(&entry).unwrap());
    hub_adapters::bind_helpers(
        &ClaudeAdapter,
        &f.paths,
        std::path::Path::new(env!("CARGO_BIN_EXE_agenthub")),
        "demo",
        &mut entry,
    )
    .unwrap();
    let plan = ClaudeAdapter
        .plan(
            path,
            &Entries::from([("demo".into(), old)]),
            owner,
            Entries::from([("demo".into(), entry)]),
            &Default::default(),
        )
        .unwrap();
    let journal = Journal::new(vec![plan.patch]).unwrap();
    store.record(&journal).unwrap();
    let patch = &journal.files[0];
    store
        .begin_with_snapshot(&journal.tx_id, false, patch, &[], Some(snapshot))
        .unwrap();
    ClaudeAdapter.apply(&f.paths, store.lock(), patch).unwrap();
    // Drop the lock after the harness CAS, before finish publishes the snapshot.
    journal.tx_id
}

fn fixture_files(
    root: &std::path::Path,
) -> std::collections::BTreeMap<PathBuf, (std::time::SystemTime, Vec<u8>)> {
    let mut files = std::collections::BTreeMap::new();
    for item in fs::read_dir(root).unwrap() {
        let path = item.unwrap().path();
        if path.is_dir() {
            files.extend(fixture_files(&path));
        } else {
            let stamp = fs::metadata(&path).unwrap().modified().unwrap();
            files.insert(path.clone(), (stamp, fs::read(path).unwrap()));
        }
    }
    files
}

#[test]
fn r2_read_only_recovery_matches_writable_recovery_without_publishing() {
    use hub_core::state::{AppliedSnapshot, Store};
    let f = Fixture::new();
    let tx = interrupt_secret_sync(&f);
    assert!(!f.paths.data_dir().join("applied-mcp.json").exists());
    let before = fixture_files(f.home.path());
    let status = f.run(&["status", "--json"], 0);
    assert_eq!(fixture_files(f.home.path()), before);
    let dry = f.run(&["sync", "--dry-run"], 0);
    assert_eq!(fixture_files(f.home.path()), before);

    assert!(f.run(&["sync"], 0).contains("Already in sync"));
    assert_eq!(f.run(&["status", "--json"], 0), status);
    assert_eq!(f.run(&["sync", "--dry-run"], 0), dry);
    let store = Store::open(&f.paths).unwrap();
    assert!(store.ledger.pending.is_none());
    assert_eq!(store.ledger.active, [tx]);
    let snapshot = AppliedSnapshot::load(&f.paths, store.lock())
        .unwrap()
        .unwrap();
    assert_eq!(
        json!(snapshot.servers["demo"].secret_env["KEY"]),
        "secret://demo/KEY"
    );
}

fn interrupted_with_older_snapshot() -> Fixture {
    let f = Fixture::new();
    f.run(&["init"], 0);
    f.run(&["sync"], 0);
    interrupt_secret_sync(&f);
    f
}

#[test]
fn r2_dry_run_prefers_landed_intent_over_an_older_disk_snapshot() {
    let f = interrupted_with_older_snapshot();
    let before = fixture_files(f.home.path());
    f.run(&["sync", "--dry-run"], 0);
    assert_eq!(fixture_files(f.home.path()), before);
}

#[test]
fn r2_preview_validates_only_a_landed_pending_runtime() {
    use hub_core::state::Store;
    let f = Fixture::new();
    f.run(&["init"], 0);
    f.run(&["sync"], 0);
    interrupt_secret_sync(&f);
    {
        let mut store = Store::open(&f.paths).unwrap();
        let pending = store.ledger.pending.as_mut().unwrap();
        pending.snapshot.as_mut().unwrap().canonical_config_dir = f.paths.data_dir().to_owned();
        store.save().unwrap();
    }
    let before = fixture_files(f.home.path());
    f.run(&["status", "--json"], 1);
    f.run(&["sync", "--dry-run"], 1);
    assert_eq!(fixture_files(f.home.path()), before);

    // Without a matching target the invalid intent must not take effect.
    f.seed(&json!({"mcpServers":{"demo":{"command":"prior"}}}));
    let before = fixture_files(f.home.path());
    f.run(&["status", "--json"], 2);
    f.run(&["sync", "--dry-run"], 2);
    assert_eq!(fixture_files(f.home.path()), before);
}

#[test]
fn warn_005_recovered_previews_require_a_private_snapshot_destination() {
    let f = interrupted_with_older_snapshot();
    let path = f.paths.data_dir().join("applied-mcp.json");
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    #[cfg(unix)]
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    #[cfg(windows)]
    {
        // Copy the same bytes to a file inheriting its default DACL.
        let bytes = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        fs::write(&path, bytes).unwrap();
    }
    assert!(assert_private_file(&path).is_err());
    let before = fixture_files(f.home.path());
    let commands = [&["status", "--json"][..], &["sync", "--dry-run"], &["sync"]];
    let results = commands.map(|args| {
        let output = f.command(args).output().unwrap();
        let code = output.status.code().unwrap();
        println!("insecure destination: {args:?} exited {code}");
        assert_eq!(fixture_files(f.home.path()), before);
        assert!(assert_private_file(&path).is_err());
        (code, output)
    });
    assert_eq!(results.each_ref().map(|r| r.0), [1, 1, 1]);
    for (_, output) in results {
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("permissions"));
    }
    #[cfg(unix)]
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    #[cfg(windows)]
    {
        let bytes = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        hub_core::fs::CasFileWriter::update_data(
            &f.paths,
            std::path::Path::new("applied-mcp.json"),
            |_| Ok(bytes.clone()),
        )
        .unwrap();
    }
    assert_private_file(&path).unwrap();
    let restored = fixture_files(f.home.path());
    for args in commands {
        f.run(args, 0);
        println!("private destination: {args:?} exited 0");
        if args.len() > 1 {
            assert_eq!(fixture_files(f.home.path()), restored);
        }
    }
    assert!(ledger(&f)["pending"].is_null());
    let snapshot: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(
        snapshot["servers"]["demo"]["secret_env"]["KEY"],
        "secret://demo/KEY"
    );
}

#[path = "workflow/eject.rs"]
mod eject;
#[path = "workflow/shims.rs"]
mod shims;

#[path = "workflow/adopt.rs"]
mod adopt;
