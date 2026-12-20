use super::*;
use hub_core::config::{Config, Kind};

fn config(f: &Fixture, kind: Kind) -> Config {
    let file = match kind {
        Kind::Hub => "hub.toml",
        Kind::Mcp => "mcp.toml",
    };
    Config::parse(
        kind,
        &fs::read_to_string(f.paths.config_dir().join(file)).unwrap(),
    )
    .unwrap()
}

#[test]
fn adopt_r1_block_001_quarantines_keyword_and_single_dash_arguments() {
    let f = Fixture::new();
    let marker = format!("SYNTHETIC{}", std::process::id());
    let mut servers = json!({});
    for key in ["Pwd", "cookie", "signature", "bearer", "private"] {
        let assignment = format!("Host=db;{key}={marker};");
        let expansion = format!("\u{24}{{DB_{key}:-{marker}}}");
        servers[key] = json!({"command":"example","args":[assignment]});
        servers[format!("expand_{key}")] = json!({"command":"example","args":[expansion]});
    }
    for flag in ["-api-key", "-token", "-secret", "-password"] {
        servers[format!("flag{flag}")] = json!({"command":"example","args":[flag,marker]});
    }
    let count = servers.as_object().unwrap().len();
    f.seed(&json!({"mcpServers":servers}));
    let original = fs::read(&f.target).unwrap();
    let preview = f.run(&["adopt", "--dry-run"], 0);
    let applied = f.run(&["adopt"], 0);
    assert_eq!(preview.matches("QUARANTINED").count(), count);
    assert_eq!(applied.matches("QUARANTINED").count(), count);
    assert!(original == fs::read(&f.target).unwrap());
    f.run(&["status", "--json"], 0);
    f.run(&["sync", "--dry-run"], 0);
    for bytes in contents(f.paths.config_dir())
        .into_values()
        .chain(contents(f.paths.data_dir()).into_values())
    {
        assert!(!String::from_utf8_lossy(&bytes).contains(&marker));
    }
}

fn assert_unclaimed(f: &Fixture, names: &[&str]) {
    let hub = config(f, Kind::Hub);
    let state = f.paths.data_dir().join("state.json");
    let ledger = if state.exists() {
        fs::read_to_string(state).unwrap()
    } else {
        String::new()
    };
    for name in names {
        assert!(!f.paths.config_dir().join("skills").join(name).exists());
        assert!(!hub.document().to_string().contains(name));
        assert!(!ledger.contains(name));
    }
}

#[cfg(unix)]
#[test]
fn adopt_r1_block_002_cross_root_and_dangling_links_do_not_block_sync() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let root = fs::canonicalize(f.home.path()).unwrap();
    let claude = root.join(".claude/skills");
    let agents = root.join(".agents/skills");
    let agy = root.join(".gemini/config/skills");
    write(claude.join("first/SKILL.md"), "a");
    write(agents.join("second/SKILL.md"), "b");
    write(claude.join("third/SKILL.md"), "c");
    fs::create_dir_all(&agy).unwrap();
    symlink(claude.join("first"), agents.join("first")).unwrap();
    symlink(agents.join("second"), agy.join("second")).unwrap();
    symlink(root.join("missing"), agents.join("third")).unwrap();
    let original = contents(&root);
    let preview = f.run(&["adopt", "--dry-run"], 0);
    assert!(original == contents(&root));
    let report = f.run(&["adopt"], 0);
    f.run(&["status"], 0);
    f.run(&["sync"], 0);
    assert_unclaimed(&f, &["first", "second", "third"]);
    for output in [preview, report] {
        assert!(output.contains("manual"));
    }
    for (path, bytes) in original {
        if path.is_symlink() {
            assert_eq!(
                fs::read_link(path).unwrap().as_os_str().as_encoded_bytes(),
                bytes
            );
        } else if path.is_file() {
            assert_eq!(fs::read(path).unwrap(), bytes);
        }
    }
    assert!(
        fs::read_to_string(f.paths.data_dir().join("dangling-skills.json"))
            .unwrap()
            .contains("third")
    );
}

#[test]
fn adopt_r1_block_002_case_folded_non_skills_block_partial_claims() {
    let f = Fixture::new();
    let root = f.home.path();
    for name in ["occupied", "incomplete"] {
        write(
            root.join(".agents/skills").join(name).join("SKILL.md"),
            "body",
        );
    }
    write(root.join(".claude/skills/Occupied"), "file");
    write(
        root.join(".gemini/config/skills/INCOMPLETE/other"),
        "not a skill",
    );
    f.run(&["adopt"], 0);
    assert_unclaimed(&f, &["occupied", "incomplete"]);
    f.run(&["status"], 0);
    f.run(&["sync"], 0);
}

#[test]
fn adopt_r1_block_003_legacy_skills_stay_enabled_without_duplicates() {
    let f = Fixture::new();
    let root = f.home.path();
    let codex = root.join("custom");
    let file = codex.join("config.toml");
    let prior = "# keep\n";
    write(file.clone(), prior);
    for name in ["legacy", "paired"] {
        write(codex.join("skills").join(name).join("SKILL.md"), "body");
    }
    write(root.join(".claude/skills/paired/SKILL.md"), "body");
    write(root.join(".gemini/skills/cliOnly/SKILL.md"), "body");
    let output = f.run(&["adopt"], 0);
    f.run(&["sync"], 0);
    assert_eq!(fs::read_to_string(file).unwrap(), prior);
    assert!(output.contains("migrate") && output.contains("cliOnly"));
    assert_unclaimed(&f, &["legacy", "paired", "cliOnly"]);
    for name in ["legacy", "paired"] {
        assert!(!root.join(".agents/skills").join(name).exists());
        assert_eq!(
            fs::read(codex.join("skills").join(name).join("SKILL.md")).unwrap(),
            b"body"
        );
    }
}

#[test]
fn adopt_r1_block_003_disabled_harness_only_stays_unmanaged() {
    let f = Fixture::new();
    f.run(&["init"], 0);
    write(
        f.paths.config_dir().join("hub.toml"),
        "schema_version=1\nenabled_harnesses=['claude']\n",
    );
    write(
        f.home.path().join(".agents/skills/disabledOnly/SKILL.md"),
        "body",
    );
    f.run(&["adopt"], 0);
    assert_unclaimed(&f, &["disabledOnly"]);
    f.run(&["sync"], 0);
}

#[test]
fn adopt_r1_block_004_codex_http_auth_presence_survives_shared_and_solo() {
    let f = Fixture::new();
    let file = f.home.path().join("custom/config.toml");
    let mut text = String::new();
    for name in ["solo", "shared", "explicit"] {
        text.push_str(&format!(
            "[mcp_servers.{name}]\nurl='https://example.invalid/{name}'\n"
        ));
    }
    text.push_str("auth='oauth'\n");
    write(file.clone(), &text);
    let mut claude = json!({});
    let mut agy = json!({});
    for name in ["shared", "explicit", "noCodex"] {
        let url = format!("https://example.invalid/{name}");
        claude[name] = json!({"type":"http","url":url});
        agy[name] = json!({"serverUrl":url});
    }
    f.seed(&json!({"mcpServers":claude}));
    write(
        f.home.path().join(".gemini/config/mcp_config.json"),
        &json!({"mcpServers":agy}).to_string(),
    );
    f.run(&["adopt"], 0);
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
    let mcp = config(&f, Kind::Mcp);
    let servers = &mcp.document()["servers"];
    for name in ["shared", "solo", "explicit", "noCodex"] {
        assert!(servers[name]["harnesses"].is_array());
        assert_eq!(
            servers[name].get("auth").and_then(|v| v.as_str()),
            matches!(name, "explicit" | "noCodex").then_some("oauth")
        );
    }
    f.run(&["sync"], 0);
    assert_eq!(fs::read_to_string(file).unwrap(), text);
}

#[cfg(unix)]
fn mount(f: &Fixture, kit: &str, name: &str) {
    let root = fs::canonicalize(f.home.path()).unwrap();
    let source = root.join(kit).join(name);
    write(source.join("SKILL.md"), "body");
    let dir = root.join(".claude/skills");
    fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(source, dir.join(name)).unwrap();
}

#[cfg(unix)]
#[test]
fn adopt_r1_warn_002_repeat_mount_extends_only_linked_names() {
    let f = Fixture::new();
    mount(&f, "kit", "first");
    write(f.home.path().join("kit/other/SKILL.md"), "body");
    f.run(&["adopt"], 0);
    mount(&f, "kit", "second");
    let before = contents(f.home.path());
    f.run(&["adopt", "--dry-run"], 0);
    assert!(before == contents(f.home.path()));
    f.run(&["adopt"], 0);
    f.run(&["adopt"], 0);
    let hub = config(&f, Kind::Hub);
    let mounts = hub.document()["skills"]["external_sources"]
        .as_array_of_tables()
        .unwrap();
    assert_eq!(mounts.len(), 1);
    let names = mounts.get(0).unwrap()["include"].as_array().unwrap();
    assert_eq!(
        names
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect::<Vec<_>>(),
        ["first", "second"]
    );
    f.run(&["sync"], 0);
    assert!(!f.home.path().join(".claude/skills/other").exists());
}

#[cfg(unix)]
#[test]
fn adopt_r1_warn_002_sparse_mount_ids_are_reserved_ignoring_case() {
    let f = Fixture::new();
    mount(&f, "kit", "first");
    f.run(&["adopt"], 0);
    let path = f.paths.config_dir().join("hub.toml");
    let hub = fs::read_to_string(&path)
        .unwrap()
        .replace("adopted_1", "Adopted_2");
    write(path, &hub);
    mount(&f, "other", "second");
    f.run(&["adopt"], 0);
    let hub = config(&f, Kind::Hub);
    assert_eq!(
        hub.document()["skills"]["external_sources"]
            .as_array_of_tables()
            .unwrap()
            .len(),
        2
    );
    f.run(&["sync"], 0);
}

#[test]
fn adopt_r1_warn_002_explicit_overlays_override_defaults_only_for_their_targets() {
    let f = Fixture::new();
    f.run(&["init"], 0);
    write(
        f.paths.config_dir().join("hub.toml"),
        "schema_version=1\nenabled_harnesses=['claude','codex','antigravity']\n",
    );
    write(
        f.paths.config_dir().join("mcp.toml"),
        "schema_version=1\n[defaults]\nharnesses=['claude']\n",
    );
    f.seed(&json!({"mcpServers":{"shared":{"command":"one"}}}));
    let file = f.home.path().join("custom/config.toml");
    write(file.clone(), "[mcp_servers.shared]\ncommand='two'\n");
    f.run(&["adopt"], 0);
    f.run(&["sync", "--dry-run"], 0);
    let mcp = config(&f, Kind::Mcp);
    use hub_adapters::{AntigravityAdapter, ClaudeAdapter, CodexAdapter, HarnessAdapter};
    assert_eq!(
        ClaudeAdapter.desired(&mcp).unwrap()["shared"]["command"],
        "one"
    );
    assert_eq!(
        CodexAdapter.desired(&mcp).unwrap()["shared"]["command"],
        "two"
    );
    assert!(AntigravityAdapter.desired(&mcp).unwrap().is_empty());
}
