use super::*;
use std::{path::Path, time::SystemTime};

const ALL: &str = "'claude','codex','antigravity'";
const MOUNT: &str = "[[skills.external_sources]]\nid='kit'\npath='~/kit'\n";
const BOTH: &str = "[skills.overrides.demo]\nmanual_only=true\nhide_from_menu=true\n";
const ROOTS: [&str; 3] = [".claude/skills", ".agents/skills", ".gemini/config/skills"];
const MARKDOWN: &str = "---\r\nname: demo # keep\r\ndescription: |\r\n  example\r\n---\r\nbody\r\n";
const AGENTS:&str="interface:\n  display_name: 'Demo'\npolicy:\n  allow_implicit_invocation: true # keep\n  other: 'yes'\n";

fn configure(f: &Fixture, enabled: &str, body: &str) {
    fs::write(
        f.paths.config_dir().join("hub.toml"),
        format!("schema_version=1\nenabled_harnesses=[{enabled}]\n{body}"),
    )
    .unwrap();
}
fn skill(root: &Path, name: &str) -> PathBuf {
    let path = root.join(name);
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("SKILL.md"), MARKDOWN).unwrap();
    path
}
fn setup() -> (Fixture, PathBuf) {
    let f = Fixture::new();
    f.run(&["init"], 0);
    let path = skill(&f.paths.config_dir().join("skills"), "demo");
    (f, path)
}

#[test]
fn all_seven_subsets_policy_status_sync_rollback() {
    for mask in 1..8 {
        let (f, src) = setup();
        let enabled = ["'claude'", "'codex'", "'antigravity'"]
            .into_iter()
            .enumerate()
            .filter_map(|(i, id)| (mask & (1 << i) != 0).then_some(id))
            .collect::<Vec<_>>()
            .join(",");
        configure(&f, &enabled, BOTH);
        let status: Value = serde_json::from_str(&f.run(&["status", "--json"], 2)).unwrap();
        assert_eq!(status["skills"]["clean"], false);
        let dry = f.run(&["sync", "--dry-run"], 2);
        assert_eq!(dry.contains("unsupported on Codex"), mask & 2 != 0);
        assert_eq!(dry.contains("unsupported on Antigravity"), mask & 4 != 0);
        assert_eq!(fs::read_to_string(src.join("SKILL.md")).unwrap(), MARKDOWN);
        assert!(!src.join("agents").exists());
        f.run(&["sync"], 0);
        for (i, root) in ROOTS.iter().enumerate() {
            let path = f.home.path().join(root).join("demo");
            assert_eq!(path.exists(), mask & (1 << i) != 0);
            if path.exists() {
                assert_eq!(fs::canonicalize(&path).unwrap(), src)
            }
        }
        let md = fs::read_to_string(src.join("SKILL.md")).unwrap();
        assert!(md.ends_with(&MARKDOWN[5..]));
        assert_eq!(md.contains("disable-model-invocation: true"), mask & 1 != 0);
        assert_eq!(md.contains("user-invocable: false"), mask & 1 != 0);
        assert_eq!(md.contains("disable-slash-command: true"), mask & 4 != 0);
        let yaml = src.join("agents/openai.yaml");
        assert_eq!(yaml.exists(), mask & 2 != 0);
        if yaml.exists() {
            assert!(fs::read_to_string(yaml)
                .unwrap()
                .contains("allow_implicit_invocation: false"))
        }
        f.run(&["status"], 0);
        f.run(&["sync", "--dry-run"], 0);
        assert!(f.run(&["sync"], 0).contains("Already in sync"));
        f.run(&["rollback"], 0);
        assert_eq!(fs::read_to_string(src.join("SKILL.md")).unwrap(), MARKDOWN);
        assert!(!src.join("agents").exists());
        for root in ROOTS {
            assert!(fs::symlink_metadata(f.home.path().join(root).join("demo")).is_err())
        }
    }
}

fn snapshot(dir: &Path) -> Vec<(PathBuf, SystemTime, Vec<u8>)> {
    let mut result = vec![(
        dir.to_owned(),
        dir.metadata().unwrap().modified().unwrap(),
        vec![],
    )];
    for item in fs::read_dir(dir).unwrap() {
        let path = item.unwrap().path();
        if path.is_dir() {
            result.extend(snapshot(&path))
        } else {
            result.push((
                path.clone(),
                path.metadata().unwrap().modified().unwrap(),
                fs::read(path).unwrap(),
            ))
        }
    }
    result.sort();
    result
}

#[test]
fn external_mount_is_read_only_across_entire_lifecycle() {
    let f = Fixture::new();
    f.run(&["init"], 0);
    let kit = f.home.path().join("kit");
    let src = skill(&kit, "demo");
    fs::create_dir(src.join("agents")).unwrap();
    fs::write(src.join("agents/openai.yaml"), AGENTS).unwrap();
    configure(&f, ALL, &format!("{MOUNT}{BOTH}"));
    let before = snapshot(&kit);
    for (cmd, code) in [
        (&["status"][..], 2),
        (&["sync", "--dry-run"], 2),
        (&["sync"], 0),
        (&["status", "--json"], 0),
        (&["rollback"], 0),
    ] {
        let text = f.run(cmd, code);
        if cmd[0] != "rollback" {
            assert!(text.contains("read-only in v0.1"), "{text}")
        }
        if cmd == ["sync"] {
            for root in ROOTS {
                assert_eq!(
                    fs::canonicalize(f.home.path().join(root).join("demo")).unwrap(),
                    fs::canonicalize(&src).unwrap()
                );
            }
        }
        assert_eq!(before, snapshot(&kit));
    }
}

#[test]
fn policy_toggle_and_scoped_manifest_roundtrip_with_mcp() {
    let (f, src) = setup();
    let second = skill(&f.paths.config_dir().join("skills"), "other");
    fs::create_dir(src.join("agents")).unwrap();
    fs::write(src.join("agents/openai.yaml"), AGENTS).unwrap();
    configure(&f,ALL,"[skills.overrides.demo]\nharnesses=['codex']\nmanual_only=true\n[skills.overrides.other]\nharnesses=['antigravity']\nhide_from_menu=true\n");
    let toml = f.home.path().join("custom/config.toml");
    let json = f.home.path().join(".gemini/config/skills.json");
    let initial = "# settings\n[[skills.config]]\nname='mine' # keep\nenabled=false\n";
    let initial_json =
        r#"{"entries":{"mine":1.00e2}, "include_only":["other"], "exclude":["mine"]}"#;
    for (path, raw) in [(&toml, initial), (&json, initial_json)] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, raw).unwrap();
    }
    fs::write(
        f.paths.config_dir().join("mcp.toml"),
        "schema_version=1\n[servers.sample]\ncommand='fixture'\nharnesses=['codex']\n",
    )
    .unwrap();
    f.run(&["sync"], 0);
    f.run(&["status"], 0);
    let synced = fs::read_to_string(&toml).unwrap();
    assert!(
        synced.contains("name = \"other\"")
            && synced.contains("sample")
            && synced.starts_with(initial)
    );
    assert_eq!(
        fs::read_to_string(&json).unwrap(),
        initial_json.replace("[\"mine\"]", "[\"mine\",\"demo\"]")
    );
    assert_eq!(
        fs::read_to_string(src.join("agents/openai.yaml")).unwrap(),
        AGENTS.replace("true", "false")
    );
    assert!(fs::read_to_string(second.join("SKILL.md"))
        .unwrap()
        .contains("disable-slash-command: true"));
    configure(&f, ALL, "");
    f.run(&["sync"], 0);
    assert_eq!(fs::read_to_string(&json).unwrap(), initial_json);
    assert_eq!(
        fs::read_to_string(src.join("agents/openai.yaml")).unwrap(),
        AGENTS
    );
    f.run(&["rollback"], 0);
    assert_eq!(fs::read_to_string(&toml).unwrap(), synced);
    f.run(&["rollback"], 0);
    assert_eq!(fs::read_to_string(&json).unwrap(), initial_json);
    assert_eq!(
        fs::read_to_string(src.join("agents/openai.yaml")).unwrap(),
        AGENTS
    );
    assert_eq!(
        fs::read_to_string(second.join("SKILL.md")).unwrap(),
        MARKDOWN
    );
    f.run(&["rollback"], 0);
    assert_eq!(fs::read_to_string(&toml).unwrap(), initial);
}

#[test]
fn case_collisions_and_unmanaged_directories_fail_before_edits() {
    let (f, src) = setup();
    skill(&f.home.path().join("kit"), "DEMO");
    configure(&f, ALL, MOUNT);
    assert!(f.run(&["sync"], 1).contains("duplicate"));
    configure(&f, ALL, BOTH);
    let live = skill(&f.home.path().join(ROOTS[2]), "DEMO");
    f.run(&["sync"], 1);
    assert_eq!(fs::read_to_string(src.join("SKILL.md")).unwrap(), MARKDOWN);
    assert_eq!(fs::read_to_string(live.join("SKILL.md")).unwrap(), MARKDOWN);
    assert!(!f.home.path().join(ROOTS[0]).exists());
}

#[cfg(unix)]
#[test]
fn refuse_nested_symlink_redirected_root_and_redirected_rollback() {
    use std::os::unix::fs::symlink;
    let (f, src) = setup();
    let kit = f.home.path().join("kit");
    skill(&kit, "other");
    let before = snapshot(&kit);
    configure(&f, ALL, &format!("{MOUNT}{BOTH}"));
    symlink(&kit, src.join("agents")).unwrap();
    f.run(&["sync"], 1);
    fs::remove_file(src.join("agents")).unwrap();
    let root = f.home.path().join(".claude");
    symlink(&kit, &root).unwrap();
    f.run(&["sync"], 1);
    fs::remove_file(&root).unwrap();
    f.run(&["sync"], 0);
    let link = root.join("skills/demo");
    fs::remove_file(&link).unwrap();
    symlink(&kit, &link).unwrap();
    f.run(&["rollback"], 1);
    assert_eq!(fs::read_link(&link).unwrap(), kit);
    assert_eq!(snapshot(&kit), before);
}

#[test]
fn populated_harness_files_and_external_policy_exclusions_coexist() {
    let f = Fixture::new();
    f.run(&["init"], 0);
    let kit = f.home.path().join("kit");
    skill(&kit, "demo");
    let baseline = snapshot(&kit);
    configure(&f, ALL, &format!("{MOUNT}{BOTH}harnesses=['codex']\n"));
    f.seed(&json!({"mcpServers":{}}));
    for (name, bytes) in [
        ("custom/config.toml", "# keep\n"),
        (
            ".gemini/config/skills.json",
            r#"{"entries": {"keep":true}}"#,
        ),
    ] {
        let path = f.home.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    f.run(&["sync"], 0);
    f.run(&["status"], 0);
    f.run(&["rollback"], 0);
    assert_eq!(
        fs::read_to_string(f.home.path().join(".gemini/config/skills.json")).unwrap(),
        r#"{"entries": {"keep":true}}"#
    );
    assert_eq!(snapshot(&kit), baseline);
}

fn updated_managed_copy() -> (Fixture, PathBuf, PathBuf) {
    use hub_core::{
        skills::{
            linker::{Link, Tier},
            tree_hash::tree_hash,
        },
        state::{HarnessId, Store},
    };
    let (f, source) = setup();
    let root = fs::canonicalize(f.home.path()).unwrap().join(ROOTS[0]);
    let live = root.join("demo");
    fs::create_dir_all(&root).unwrap();
    let link = Link {
        source: source.clone(),
        tier: Tier::ManagedCopy {
            hash: tree_hash(&source).unwrap(),
        },
    };
    link.install(&live).unwrap();
    {
        let mut store = Store::open(&f.paths).unwrap();
        store.ledger.skills.roots.insert(HarnessId::Claude, root);
        store
            .ledger
            .skills
            .links
            .entry(HarnessId::Claude)
            .or_default()
            .insert("demo".into(), link);
        store.save().unwrap();
    }
    f.run(&["status"], 0);
    fs::write(source.join("SKILL.md"), "updated").unwrap();
    f.run(&["sync"], 0);
    assert_eq!(
        fs::read_to_string(live.join("SKILL.md")).unwrap(),
        "updated"
    );
    f.run(&["status"], 0);
    (f, source, live)
}

#[test]
fn managed_copy_updates_journals_and_restores_the_previous_version() {
    let (f, source, live) = updated_managed_copy();
    fs::write(live.join("SKILL.md"), "user edit").unwrap();
    f.run(&["sync"], 1);
    f.run(&["rollback"], 1);
    assert_eq!(
        fs::read_to_string(live.join("SKILL.md")).unwrap(),
        "user edit"
    );
    fs::write(live.join("SKILL.md"), "updated").unwrap();
    f.run(&["rollback"], 0);
    assert_eq!(fs::read_to_string(live.join("SKILL.md")).unwrap(), MARKDOWN);
    assert_eq!(
        fs::read_to_string(source.join("SKILL.md")).unwrap(),
        "updated"
    );
}

#[cfg(unix)]
#[test]
fn old_antigravity_blocks_shared_skill_exclusions_before_writes() {
    use std::os::unix::fs::PermissionsExt;
    let (f, src) = setup();
    configure(&f, ALL, &format!("{BOTH}harnesses=['codex']\n"));
    let agy = f.home.path().join("bin/agy");
    fs::create_dir(agy.parent().unwrap()).unwrap();
    fs::write(&agy, "#!/bin/sh\necho '1.5.31'\n").unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(f.run(&["sync"], 1).contains("skills.json requires agy"));
    assert!(!src.join("agents").exists());
    assert!(!f.home.path().join(ROOTS[1]).exists());
}

#[cfg(target_os = "linux")]
#[test]
fn r1_block_005_rejects_policy_inverse_in_another_config_root() {
    let f = Fixture::new();
    let home = f.home.path();
    let run = |root: &str, cmd: &str| {
        Command::new(env!("CARGO_BIN_EXE_agenthub"))
            .env_clear()
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home.join(root))
            .env("PATH", home.join("bin"))
            .current_dir(home)
            .arg(cmd)
            .output()
            .unwrap()
            .status
            .success()
    };
    for root in ["a", "b"] {
        assert!(run(root, "init"));
        let cfg = home.join(root).join("agenthub");
        fs::write(cfg.join("hub.toml"), format!("schema_version=1\n{BOTH}")).unwrap();
        skill(&cfg.join("skills"), "demo");
    }
    assert!(run("a", "sync"));
    let file = "agenthub/skills/demo/SKILL.md";
    fs::copy(home.join("a").join(file), home.join("b").join(file)).unwrap();
    let link = home.join(ROOTS[0]).join("demo");
    let ledger = f.paths.data_dir().join("state.json");
    let capture = || {
        (
            snapshot(&home.join("a")),
            snapshot(&home.join("b")),
            fs::read_link(&link).unwrap(),
            fs::read(&ledger).unwrap(),
        )
    };
    let before = capture();
    assert!(!run("b", "rollback"));
    assert_eq!(before, capture());
}

const CLAUDE_ONLY: &str = "[skills.overrides.demo]\nharnesses=['claude']\nmanual_only=true\n";
const CODEX_ONLY: &str = "[skills.overrides.demo]\nharnesses=['codex']\nmanual_only=true\n";

fn excluded_collision(root: usize, settings: &str) {
    for name in ["demo", "DEMO"] {
        let (f, src) = setup();
        configure(&f, ALL, settings);
        let live = skill(&f.home.path().join(ROOTS[root]), name);
        let before = (snapshot(&src), snapshot(&live));
        f.run(&["sync"], 1);
        assert_eq!(before, (snapshot(&src), snapshot(&live)));
        for path in ["custom/config.toml", ".gemini/config/skills.json"] {
            assert!(!f.home.path().join(path).exists())
        }
    }
}
#[test]
fn r1_block_002_excluded_codex() {
    excluded_collision(1, CLAUDE_ONLY)
}
#[test]
fn r1_block_002_excluded_antigravity() {
    excluded_collision(2, CODEX_ONLY)
}

#[cfg(unix)]
#[test]
fn r1_block_003_preflight_both_policy_parents() {
    use std::os::unix::fs::PermissionsExt;
    let (f, src) = setup();
    configure(&f, ALL, BOTH);
    let dir = src.join("agents");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("openai.yaml"), AGENTS).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o770)).unwrap();
    let before = snapshot(&src);
    f.run(&["sync"], 1);
    assert_eq!(before, snapshot(&src));
    assert!(!f.paths.data_dir().join("state.json").exists());
}

#[test]
fn r1_block_004_codex_provenance() {
    let (f, _) = setup();
    configure(&f, ALL, CLAUDE_ONLY);
    f.run(&["sync"], 0);
    let path = f.home.path().join("custom/config.toml");
    fs::write(
        f.paths.config_dir().join("mcp.toml"),
        "schema_version=1\n[servers.sample]\ncommand='fixture'\nharnesses=['codex']\n",
    )
    .unwrap();
    configure(&f, ALL, "");
    f.run(&["sync"], 0);
    f.run(&["rollback"], 0);
    let both = fs::read_to_string(&path).unwrap();
    assert!(both.contains("sample") && both.contains("[[skills.config]]"));
    f.run(&["rollback"], 0);
    assert!(!fs::read_to_string(&path).unwrap().contains("sample"));
    f.run(&["rollback"], 0);
    assert!(!path.exists());
}

#[test]
fn r1_block_004_gemini_provenance() {
    let (f, _) = setup();
    configure(&f, ALL, CODEX_ONLY);
    f.run(&["sync"], 0);
    let path = f.home.path().join(".gemini/config/skills.json");
    fs::write(&path, r#"{"entries":{"custom":true},"exclude":["demo"]}"#).unwrap();
    configure(&f, ALL, "");
    f.run(&["sync"], 0);
    f.run(&["rollback"], 0);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap()["exclude"],
        json!(["demo"])
    );
    f.run(&["rollback"], 0);
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        r#"{"entries":{"custom":true}}"#
    );
}

#[test]
fn r1_warn_001_typo_keeps_links_policies_and_ledger() {
    let (f, src) = setup();
    configure(&f, "'claude'", BOTH);
    f.run(&["sync"], 0);
    let capture = || {
        (
            snapshot(&src),
            fs::canonicalize(f.home.path().join(ROOTS[0]).join("demo")).unwrap(),
            fs::read(f.paths.data_dir().join("state.json")).unwrap(),
        )
    };
    let before = capture();
    configure(&f, "'cluade'", BOTH);
    f.run(&["sync"], 1);
    assert_eq!(capture(), before);
}

#[test]
fn r1_warn_002_json_array_preserves_trivia() {
    let (f, _) = setup();
    configure(&f, ALL, CODEX_ONLY);
    let path = f.home.path().join(".gemini/config/skills.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let raw = "{\"exclude\":[\n   \"m\\u0069ne\" ,  \"other\"\n  ]}";
    fs::write(&path, raw).unwrap();
    f.run(&["sync"], 0);
    f.run(&["rollback"], 0);
    assert_eq!(fs::read_to_string(path).unwrap(), raw);
}

#[test]
fn r1_warn_003_commented_policy_at_eof() {
    let (f, src) = setup();
    configure(&f, ALL, BOTH);
    fs::create_dir(src.join("agents")).unwrap();
    let path = src.join("agents/openai.yaml");
    let raw = "interface:\n  display_name: Demo\npolicy: # keep";
    fs::write(&path, raw).unwrap();
    f.run(&["sync"], 0);
    assert!(fs::read_to_string(&path)
        .unwrap()
        .contains("# keep\n  allow_implicit_invocation: false"));
    f.run(&["rollback"], 0);
    assert_eq!(fs::read_to_string(path).unwrap(), raw);
}

#[test]
fn r2_warn_006_missing_policy_source_blocks_preview_and_mcp() {
    let (f, src) = setup();
    configure(&f, "'claude'", BOTH);
    f.run(&["sync"], 0);
    fs::rename(&src, f.home.path().join("moved")).unwrap();
    fs::write(
        f.paths.config_dir().join("mcp.toml"),
        "schema_version=1\n[servers.sample]\ncommand='fixture'\n",
    )
    .unwrap();
    let state = f.paths.data_dir().join("state.json");
    let before = fs::read(&state).unwrap();
    let backups = f.paths.data_dir().join("backups");
    let journals = snapshot(&backups);
    for args in [&["status"][..], &["sync", "--dry-run"], &["sync"]] {
        f.run(args, 1);
        assert!(!f.target.exists());
        assert_eq!(fs::read(&state).unwrap(), before);
        assert_eq!(snapshot(&backups), journals);
    }
}

#[test]
fn r3_mcp_rollback_skips_newer_skill_history() {
    let (f, src) = setup();
    configure(&f, "'claude'", BOTH);
    fs::write(
        f.paths.config_dir().join("mcp.toml"),
        "schema_version=1\n[servers.sample]\ncommand='fixture'\n",
    )
    .unwrap();
    f.run(&["sync"], 0);
    let state: Value =
        serde_json::from_slice(&fs::read(f.paths.data_dir().join("state.json")).unwrap()).unwrap();
    let tx = state["active"][0].as_str().unwrap();
    f.run(&["rollback", "--tx", tx], 0);
    assert!(f.document()["mcpServers"].get("sample").is_none());
    assert_eq!(
        fs::canonicalize(f.home.path().join(ROOTS[0]).join("demo")).unwrap(),
        src
    );
    f.run(&["rollback"], 0);
    assert_eq!(fs::read_to_string(src.join("SKILL.md")).unwrap(), MARKDOWN);
}

#[test]
fn r3_skill_journal_cap_precedes_mcp_and_ledger_commit() {
    let (f, _) = setup();
    configure(&f, ALL, CODEX_ONLY);
    f.run(&["sync"], 0);
    let manifest = f.home.path().join(".gemini/config/skills.json");
    // The removed separator belongs to the generated element.
    let raw = format!(
        "{{\"exclude\":[\"keep\",{}\"demo\"]}}",
        " ".repeat(8 * 1024 * 1024)
    );
    fs::write(&manifest, &raw).unwrap();
    configure(&f, ALL, "");
    fs::write(
        f.paths.config_dir().join("mcp.toml"),
        "schema_version=1\n[servers.sample]\ncommand='fixture'\n",
    )
    .unwrap();
    let ledger = f.paths.data_dir().join("state.json");
    let initial = fs::read(&ledger).unwrap();
    let backups = f.paths.data_dir().join("backups");
    let before = snapshot(&backups);
    for args in [&["sync", "--dry-run"][..], &["sync"]] {
        assert!(f.run(args, 1).contains("8 MiB"));
        assert!(!f.target.exists());
        assert_eq!(initial, fs::read(&ledger).unwrap());
        assert_eq!(before, snapshot(&backups));
        assert!(fs::read(&manifest).unwrap() == raw.as_bytes());
    }
}

#[test]
fn codex_secret_takeover_and_skill_exclusion_share_one_sync() {
    use hub_adapters::{CodexAdapter, HarnessAdapter};
    use hub_core::state::applied_snapshot::PLACEHOLDER;
    let (f, src) = setup();
    configure(&f, "'claude','codex'", CLAUDE_ONLY);
    let active = format!("SYNTHETIC_{}", std::process::id());
    let uri = f.with_stdin(&["secret", "set", "sample/SAMPLE"], 0, active.as_bytes());
    let uri = uri.trim();
    fs::write(f.paths.config_dir().join("mcp.toml"),format!(
        "schema_version=1\n[servers.sample]\nharnesses=['codex']\ncommand='managed'\nsecret_env={{ SAMPLE='{uri}' }}"
    )).unwrap();
    let target = f.home.path().join("custom/config.toml");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    let old = format!("SYNTHETIC_prior_{}", std::process::id());
    let original = format!("[mcp_servers.sample]\ncommand='original'\nenv={{ SAMPLE='{old}' }}\n");
    fs::write(&target, &original).unwrap();
    let snapshot = f.paths.data_dir().join("applied-mcp.json");
    let link = f.home.path().join(ROOTS[0]).join("demo");
    let status: Value = serde_json::from_str(&f.run(&["status", "--json"], 2)).unwrap();
    assert_eq!(status["skills"]["clean"], false);
    f.run(&["sync", "--dry-run", "--collision", "sample=takeover"], 2);
    assert!(!snapshot.exists() && !link.exists());
    assert_eq!(fs::read_to_string(&target).unwrap(), original);
    assert_eq!(f.run(&["secret", "list"], 0).trim(), uri);

    f.run(&["sync", "--collision", "sample=takeover"], 0);
    f.run(&["status", "--json"], 0);
    f.run(&["sync", "--dry-run"], 0);
    assert_eq!(fs::canonicalize(&link).unwrap(), src);
    let synced = fs::read_to_string(&target).unwrap();
    assert!(synced.contains("[[skills.config]]"));
    assert!(!synced.contains("SYNTHETIC") && !synced.contains(PLACEHOLDER));
    let managed = CodexAdapter.read_entries(Some(synced.as_bytes())).unwrap();
    let wrapper = &managed["sample"];
    assert_eq!(
        fs::canonicalize(wrapper["command"].as_str().unwrap()).unwrap(),
        fs::canonicalize(env!("CARGO_BIN_EXE_agenthub")).unwrap()
    );
    assert_eq!(
        wrapper["args"],
        json!([
            "run-mcp",
            "sample",
            "--data-dir",
            f.paths.data_dir(),
            "--harness",
            "codex"
        ])
    );
    assert!(wrapper.get("env").is_none() && wrapper.get("secret_env").is_none());
    let applied = fs::read(&snapshot).unwrap();
    let runtime: Value = serde_json::from_slice(&applied).unwrap();
    assert_eq!(
        runtime["harnesses"]["codex"]["sample"]["secret_env"]["SAMPLE"],
        uri
    );
    let state = ledger(&f);
    let ids = state["active"].as_array().unwrap();
    assert_eq!(ids.len(), 2);
    let references = f.run(&["secret", "list"], 0);
    assert!(references.contains(&format!(
        "secret://backup/{}/codex/sample/SAMPLE",
        ids[0].as_str().unwrap()
    )));
    f.check_storage();

    // The newer skill inverse must leave the managed MCP runtime alone.
    f.run(&["rollback"], 0);
    assert!(!link.exists());
    assert_eq!(fs::read(src.join("SKILL.md")).unwrap(), MARKDOWN.as_bytes());
    assert_eq!(fs::read(&snapshot).unwrap(), applied);
    let after_skills = fs::read_to_string(&target).unwrap();
    assert!(!after_skills.contains("[[skills.config]]"));
    assert_eq!(
        CodexAdapter
            .read_entries(Some(after_skills.as_bytes()))
            .unwrap(),
        managed
    );
    f.run(&["rollback"], 0);
    let restored = fs::read(&target).unwrap();
    let entries = CodexAdapter.read_entries(Some(&restored)).unwrap();
    assert_eq!(entries["sample"]["command"], "original");
    assert_eq!(entries["sample"]["env"]["SAMPLE"], PLACEHOLDER);
    assert!(ledger(&f)["active"].as_array().unwrap().is_empty());
    assert_eq!(f.run(&["secret", "list"], 0), references);
    f.check_storage();

    let dir = f.paths.data_dir().join("backups");
    for id in ids {
        let path = dir.join(format!("{}.journal.json", id.as_str().unwrap()));
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();
    }
    f.run(&["rollback", "--prune"], 0);
    assert!(fs::read_dir(dir).unwrap().next().is_none());
    assert_eq!(f.run(&["secret", "list"], 0).trim(), uri);
}

#[test]
fn skill_only_sync_publishes_recovered_mcp_runtime_after_preflight() {
    let (f, src) = setup();
    let tx = interrupt_secret_sync(&f);
    // Only Codex is selected now. The landed Claude runtime must not depend
    // on there being a new Claude action to publish it.
    configure(&f, "'codex'", BOTH);
    fs::write(f.paths.config_dir().join("mcp.toml"), "schema_version=1\n").unwrap();
    let applied = f.paths.data_dir().join("applied-mcp.json");
    let before = fixture_files(f.home.path());
    f.run(&["status", "--json"], 2);
    f.run(&["sync", "--dry-run"], 2);
    assert_eq!(fixture_files(f.home.path()), before);
    assert!(!applied.exists());

    f.run(&["sync"], 0);
    let state = ledger(&f);
    assert!(state["pending"].is_null());
    assert_eq!(state["active"][0], tx);
    assert_eq!(state["active"].as_array().unwrap().len(), 2);
    let runtime: Value = serde_json::from_slice(&fs::read(&applied).unwrap()).unwrap();
    assert_eq!(
        runtime["harnesses"]["claude"]["demo"]["secret_env"]["KEY"],
        "secret://demo/KEY"
    );
    assert!(src.join("agents/openai.yaml").exists());
    f.run(&["status"], 0);
    f.run(&["rollback"], 0);
    assert!(!src.join("agents").exists());
    assert_eq!(ledger(&f)["active"], json!([tx]));
    f.check_storage();
}

// Leave a backed-up takeover at the last durable boundary before the harness CAS.
fn interrupt_backed_up_takeover(f: &Fixture) -> String {
    use hub_adapters::{ClaudeAdapter, HarnessAdapter};
    use hub_core::{
        planner::Resolution,
        state::{
            applied_snapshot::PLACEHOLDER, AppliedSnapshot, BackupSecretUri, Entries, Journal,
            RuntimeSpec, Store,
        },
    };
    use hub_secrets::{FileSecretStore, SecretStore, SecretValue};
    let sample = format!("SYNTHETIC_{}", std::process::id());
    let original = json!({"command":"prior","env":{"SAMPLE":sample}});
    let desired = json!({"command":"replacement"});
    f.seed(&json!({"mcpServers":{"demo":original}}));
    let mut store = Store::open(&f.paths).unwrap();
    let mut runtime = AppliedSnapshot::load(&f.paths, store.lock())
        .unwrap()
        .unwrap();
    runtime.replace_runtime(
        ClaudeAdapter.id(),
        [("demo".into(), RuntimeSpec::from_entry(&desired).unwrap())].into(),
    );
    let plan = ClaudeAdapter
        .plan(
            f.target.clone(),
            &Entries::from([("demo".into(), original)]),
            &Default::default(),
            Entries::from([("demo".into(), desired)]),
            &[("demo".into(), Resolution::Takeover)].into(),
        )
        .unwrap();
    let mut journal = Journal::new(vec![plan.patch]).unwrap();
    let live = journal.files[0].clone();
    let reference =
        BackupSecretUri::new(&journal.tx_id, ClaudeAdapter.id(), "demo", "SAMPLE").unwrap();
    let edit = journal.files[0].edits.get_mut("demo").unwrap();
    edit.previous.as_mut().unwrap()["env"]["SAMPLE"] = PLACEHOLDER.into();
    edit.secret_refs.push(reference.clone());
    let prepared = journal.prepare().unwrap();
    store.prepare_backups(prepared.tx_id()).unwrap();
    FileSecretStore::under_lock(&f.paths, store.lock())
        .set(reference.as_str(), SecretValue::new(sample).unwrap())
        .unwrap();
    let journal = store.record_prepared(prepared).unwrap();
    store
        .begin_with_snapshot(&journal.tx_id, false, &live, &[], Some(runtime))
        .unwrap();
    journal.tx_id
}

fn rollback_after_takeover_interruption(explicit_abort: bool) {
    use hub_core::{skills::backup, state::HarnessId};
    use hub_secrets::{FileSecretStore, SecretStore};
    let (f, source, live) = updated_managed_copy();
    let skill_tx = ledger(&f)["active"][0].as_str().unwrap().to_owned();
    let saved = backup(&f.paths, &skill_tx, HarnessId::Claude, "demo")
        .unwrap()
        .join("SKILL.md");
    let journal = |tx: &str| {
        f.paths
            .data_dir()
            .join("backups")
            .join(format!("{tx}.journal.json"))
    };
    let skill_journal = journal(&skill_tx);
    let takeover = interrupt_backed_up_takeover(&f);
    let harness = fs::read(&f.target).unwrap();
    let references = || FileSecretStore::open(&f.paths).unwrap().list().unwrap();
    assert_eq!(references().len(), 1);
    assert!(ledger(&f)["pending"]["has_backups"].as_bool().unwrap());
    fs::File::options()
        .write(true)
        .open(&skill_journal)
        .unwrap()
        .set_modified(SystemTime::now() - std::time::Duration::from_secs(31 * 86400))
        .unwrap();
    let inverse = fs::read(&skill_journal).unwrap();
    assert_eq!(fs::read(&saved).unwrap(), MARKDOWN.as_bytes());

    if explicit_abort {
        f.run(&["rollback", "--tx", &takeover, "--recover", "aborted"], 0);
        assert_eq!(
            (skill_journal.exists(), saved.exists()),
            (true, true),
            "explicit abort removed skill history"
        );
        assert_eq!(fs::read(&skill_journal).unwrap(), inverse);
        assert_eq!(fs::read(&saved).unwrap(), MARKDOWN.as_bytes());
        assert_eq!(ledger(&f)["active"], json!([skill_tx]));
        assert_eq!(fs::read(&f.target).unwrap(), harness);
        assert!(references().is_empty() && !journal(&takeover).exists());
    }
    let result = f
        .command(&["rollback", "--tx", &skill_tx])
        .output()
        .unwrap();
    assert_eq!(
        (result.status.code(), skill_journal.exists(), saved.exists()),
        (Some(0), true, true),
        "rollback must preserve the requested skill history"
    );
    assert_eq!(
        fs::read(live.join("SKILL.md")).unwrap(),
        MARKDOWN.as_bytes()
    );
    assert_eq!(fs::read(source.join("SKILL.md")).unwrap(), b"updated");
    assert_eq!(fs::read(&f.target).unwrap(), harness);
    assert_eq!(fs::read(&skill_journal).unwrap(), inverse);
    assert!(references().is_empty() && !journal(&takeover).exists());
    let state = ledger(&f);
    assert!(state["pending"].is_null() && state["retiring"].is_null());
    assert_eq!(state["active"], json!([]));
    f.check_storage();
}

#[test]
fn r6_block_003_direct_rollback_preserves_aged_skill_inverse() {
    rollback_after_takeover_interruption(false);
}

#[test]
fn r6_block_003_explicit_abort_preserves_aged_skill_inverse() {
    rollback_after_takeover_interruption(true);
}

#[test]
fn aborted_takeover_cleanup_failure_keeps_marker_for_explicit_prune() {
    let (f, _, _) = updated_managed_copy();
    let active = ledger(&f)["active"].clone();
    let value = std::process::id().to_string();
    let uri = f.with_stdin(&["secret", "set", "demo/SAMPLE"], 0, value.as_bytes());
    let tx = interrupt_backed_up_takeover(&f);
    let harness = fs::read(&f.target).unwrap();
    let journal = f
        .paths
        .data_dir()
        .join("backups")
        .join(format!("{tx}.journal.json"));
    let file = f.paths.data_dir().join("secrets.json");
    let original = fs::read(&file).unwrap();
    fs::write(&file, b"{").unwrap();
    f.run(&["rollback", "--tx", &tx, "--recover", "aborted"], 1);
    let state = ledger(&f);
    assert!(state["pending"].is_null());
    assert_eq!(state["retiring"], json!([tx]));
    assert_eq!(state["active"], active);
    assert!(journal.exists());

    fs::write(file, original).unwrap();
    f.run(&["rollback", "--prune"], 0);
    assert!(!journal.exists());
    assert!(ledger(&f)["retiring"].is_null());
    assert_eq!(ledger(&f)["active"], active);
    assert_eq!(f.run(&["secret", "list"], 0), uri);
    assert_eq!(fs::read(&f.target).unwrap(), harness);
}

#[cfg(unix)]
mod r4_forward {
    use super::*;
    use std::{
        os::unix::fs::{symlink, PermissionsExt},
        process::{Output, Stdio},
        time::{Duration, Instant},
    };

    // The fixtures start with only init's process lock. Check the entire
    // data root, including any new runtime, ledger, journal or pending intent.
    fn assert_refused(
        f: &Fixture,
        before: &[(PathBuf, SystemTime, Vec<u8>)],
        dry: Option<Output>,
        apply: Output,
    ) {
        let home = f.home.path();
        let unchanged = snapshot(f.paths.data_dir()) == before;
        let harness = f.target.exists() || home.join(".claude").exists();
        let state = f.paths.data_dir().join("state.json");
        let pending = state.exists()
            && !serde_json::from_slice::<Value>(&fs::read(state).unwrap()).unwrap()
                ["pending_skills"]
                .is_null();
        // Valid configuration is back in place. Exit 2 means ordinary
        // pending changes, whereas a recovery requirement exits 1.
        let status = f.command(&["status", "--json"]).output().unwrap();
        let recovery = String::from_utf8_lossy(&status.stderr).contains("requires recovery");
        let dry_code = dry.map(|output| output.status.code());
        let apply_code = apply.status.code();
        let status_code = status.status.code();
        assert!(
            dry_code.is_none_or(|code| code == Some(1))
                && apply_code == Some(1)
                && unchanged && !harness && !pending && !recovery && status_code == Some(2),
            "dry={dry_code:?} apply={apply_code:?} data_unchanged={unchanged} harness_created={harness} pending_skills={pending} recovery={recovery} status={status_code:?}"
        );
        let report: Value = serde_json::from_slice(&status.stdout).unwrap();
        assert_eq!(report["clean"], false);
        f.run(&["sync"], 0);
        f.run(&["status"], 0);
    }

    #[test]
    fn redirected_hub_leaf_refuses_dry_run_and_apply_before_writes() {
        let f = Fixture::new();
        f.configure("command='runner'");
        let source = skill(&f.paths.config_dir().join("skills"), "demo");
        let hub = f.paths.config_dir().join("hub.toml");
        let valid = f.home.path().join("direct.toml");
        fs::rename(&hub, &valid).unwrap();
        symlink(&valid, &hub).unwrap();
        let before = snapshot(f.paths.data_dir());
        let dry = f.command(&["sync", "--dry-run"]).output().unwrap();
        assert!(
            snapshot(f.paths.data_dir()) == before
                && !f.target.exists()
                && !f.home.path().join(".claude").exists()
        );
        let apply = f.command(&["sync"]).output().unwrap();
        assert_eq!(fs::read_link(&hub).unwrap(), valid);
        assert_eq!(
            fs::read_to_string(source.join("SKILL.md")).unwrap(),
            MARKDOWN
        );
        fs::remove_file(&hub).unwrap();
        fs::rename(valid, hub).unwrap();
        assert_refused(&f, &before, Some(dry), apply);
    }

    #[test]
    fn include_revoked_during_probe_refuses_before_skill_preparation_or_mcp() {
        let f = Fixture::new();
        f.configure("command='runner'");
        let home = f.home.path();
        let kit = home.join("kit");
        skill(&kit, "alpha");
        skill(&kit, "demo");
        let sources = snapshot(&kit);
        configure(
            &f,
            "'claude'",
            &format!("{MOUNT}include=['alpha','demo']\n"),
        );
        let bin = home.join("bin");
        fs::create_dir(&bin).unwrap();
        let probe = bin.join("claude");
        fs::write(
            &probe,
            concat!(
                "#!/bin/sh\n",
                "test \"$1\" = --version || exit 1\n",
                ": > entered\n",
                "i=0\n",
                "while test ! -e resume; do\n",
                "  i=$((i+1))\n",
                "  test \"$i\" -lt 800 || exit 1\n",
                "  /bin/sleep 0.025\n",
                "done\n",
                "echo '9.0.0'\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&probe, fs::Permissions::from_mode(0o700)).unwrap();
        let before = snapshot(f.paths.data_dir());
        let mut child = f
            .command(&["sync"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !home.join("entered").exists()
            && Instant::now() < deadline
            && child.try_wait().unwrap().is_none()
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        let entered = home.join("entered").exists();
        configure(&f, "'claude'", &format!("{MOUNT}include=['alpha']\n"));
        fs::write(home.join("resume"), "").unwrap();
        let apply = child.wait_with_output().unwrap();
        assert!(entered, "version probe barrier not reached");
        assert!(snapshot(&kit) == sources);
        let conflict = String::from_utf8_lossy(&apply.stderr)
            .contains(&hub_core::Error::ConcurrentWrite.to_string());
        assert_refused(&f, &before, None, apply);
        assert!(conflict, "expected an input conflict");
        assert!(home.join(ROOTS[0]).join("alpha").is_symlink());
        assert!(!home.join(ROOTS[0]).join("demo").exists());
    }
}
