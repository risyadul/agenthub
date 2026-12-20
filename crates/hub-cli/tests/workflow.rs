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
        let target = home.path().join(".claude.json");
        Self {
            home,
            paths,
            target,
        }
    }

    fn run(&self, args: &[&str], code: i32) -> String {
        let root = self.home.path();
        let output = Command::new(env!("CARGO_BIN_EXE_agenthub"))
            .current_dir(root)
            .env_clear()
            .env("HOME", root)
            .env("USERPROFILE", root)
            .env("APPDATA", root.join("AppData/Roaming"))
            .env("LOCALAPPDATA", root.join("AppData/Local"))
            .env("PATH", root.join("bin"))
            .args(args)
            .output()
            .unwrap();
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
                    assert!(!fs::read_to_string(&path).unwrap().contains("SYNTHETIC"));
                    assert_private_file(&path).unwrap();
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
fn secret_takeover_is_refused_before_any_write() {
    for entry in [
        json!({"command":"test","env":{"KEY":"SYNTHETIC_ENV"}}),
        json!({"url":"https://example.invalid","headers":{"X":"SYNTHETIC_HEADER"}}),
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
        ("args", "API_KEY="),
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
        "API_TOKEN=example.2",
    ] {
        let entry = json!({"args":[arg]});
        assert!(!hub_core::state::safe_entry(&entry));
        assert!(
            !hub_core::redact::json(&entry).to_string().contains(".1")
                && !hub_core::redact::json(&entry).to_string().contains(".2")
        );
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
