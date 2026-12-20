use super::*;
use std::{collections::BTreeMap, path::Path};

fn write(path: PathBuf, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn contents(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut result = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        let data = if path.is_symlink() {
            fs::read_link(&path)
                .unwrap()
                .as_os_str()
                .as_encoded_bytes()
                .to_vec()
        } else if path.is_dir() {
            result.extend(contents(&path));
            vec![]
        } else {
            fs::read(&path).unwrap()
        };
        result.insert(path, data);
    }
    result
}

#[test]
fn adopt_workstation() {
    let f = Fixture::new();
    let root = fs::canonicalize(f.home.path()).unwrap();
    let codex = root.join("custom/config.toml");
    let agy = root.join(".gemini/config/mcp_config.json");
    let marker = format!("SYNTHETIC-{}", std::process::id());
    let query = format!(
        r#""inline" : {{ "type":"http",  "url":"https://example.invalid/?api_key={marker}" }}"#
    );
    let arg = format!(r#""flag":{{"command":"example", "args" : [ "--api-key", "{marker}" ]}}"#);
    let locked = format!("[mcp_servers.node_repl]\ncommand = 'managed'\nargs = [ '{marker}' ]\n");
    let claude = format!(
        r#"{{"state":1,"mcpServers":{{
        {query}, {arg},
        "shared":{{"command":"example","env":{{"INPUT":"{marker}"}}}},
        "remote":{{"type":"http","url":"https://example.invalid/mcp","headers":{{"Authorization":"{marker}"}}}},
        "native":{{"type":"http","url":"https://example.invalid/native"}}
    }}}}"#
    );
    write(f.target.clone(), &claude);
    write(codex.clone(),&format!("{locked}[mcp_servers.shared]\ncommand='example'\nenabled=false\n[mcp_servers.shared.env]\nINPUT='{marker}'\n[mcp_servers.api]\nurl='https://example.invalid/api'\nhttp_headers={{Authorization='{marker}'}}\n[mcp_servers.native]\nurl='https://example.invalid/native'\nauth='oauth'\n[mcp_servers.duplicate]\nurl='https://example.invalid/tools'\n[plugins.\"tools@local\"]\nenabled=true\n"));
    write(
        root.join("custom/plugins/cache/local/tools/1/.mcp.json"),
        include_str!("../../../hub-adapters/tests/fixtures/codex/plugin.json"),
    );
    write(
        agy.clone(),
        &format!(
            r#"{{"mcpServers":{{"shared":{{"command":"example","env":{{"INPUT":"{marker}"}},"disabled":true}},"native":{{"serverUrl":"https://example.invalid/native"}},{arg}}}}}"#
        ),
    );
    for (h, body) in [(".claude", "first"), (".agents", "second")] {
        write(root.join(h).join("skills/common/SKILL.md"), "same\n");
        write(root.join(h).join("skills/common/tool"), "same asset");
        write(
            root.join(h).join("skills/drift/SKILL.md"),
            &format!("title\n{body}\n{marker}"),
        );
    }
    for name in [".system", "synced"] {
        write(
            root.join("custom/skills").join(name).join("app/SKILL.md"),
            &marker,
        );
    }
    #[cfg(unix)]
    {
        let mount = root.join("kit/skills");
        write(mount.join("external/SKILL.md"), "external");
        write(mount.join("unrelated/SKILL.md"), "unrelated");
        std::os::unix::fs::symlink(mount.join("external"), root.join(".claude/skills/external"))
            .unwrap();
        std::os::unix::fs::symlink(root.join("missing"), root.join(".claude/skills/dangling"))
            .unwrap();
    }
    let before = contents(&root);
    let preview = f.run(&["adopt", "--dry-run"], 0);
    assert!(before == contents(&root));
    let output = f.run(&["adopt"], 0);
    for report in [&preview, &output] {
        for phrase in [
            "QUARANTINED",
            "Migrate",
            "COVERED_BY_PLUGIN",
            "AppManaged",
            "Rotate",
            "--- claude/drift/SKILL.md",
            "+++ agents/drift/SKILL.md",
            "@@ -2,1 +2,1 @@",
        ] {
            assert!(report.contains(phrase), "missing {phrase}");
        }
    }
    let config = f.paths.config_dir();
    let data = f.paths.data_dir();
    let store = data.join("secrets.json");
    assert_private_file(&store).unwrap();
    let secrets: Value = serde_json::from_slice(&fs::read(&store).unwrap()).unwrap();
    assert!(secrets["secret://shared/INPUT"] == marker);
    assert!(secrets["secret://remote/Authorization"] == marker);
    assert!(secrets["secret://api/Authorization"] == marker);
    assert_eq!(
        secrets
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| k.starts_with("secret://backup/"))
            .count(),
        5
    );
    let mcp = fs::read_to_string(config.join("mcp.toml")).unwrap();
    assert!(mcp.contains("secret://shared/INPUT") && mcp.contains("oauth"));
    for name in ["duplicate", "inline", "flag", "node_repl"] {
        assert!(!mcp.contains(name))
    }
    let snapshot: Value =
        serde_json::from_slice(&fs::read(data.join("applied-mcp.json")).unwrap()).unwrap();
    for id in ["claude", "codex", "antigravity"] {
        assert_eq!(snapshot["harnesses"][id]["shared"]["command"], "example");
        assert_eq!(
            snapshot["harnesses"][id]["native"]["url"],
            "https://example.invalid/native"
        );
    }
    assert!(snapshot["harnesses"]["codex"]["remote"].is_null());
    for (path, bytes) in contents(config).into_iter().chain(contents(data)) {
        if path != store {
            assert!(!String::from_utf8_lossy(&bytes).contains(&marker))
        }
    }
    let now = fs::read_to_string(&f.target).unwrap();
    assert!(now.contains(&query) && now.contains(&arg));
    assert_eq!(now.matches(&marker).count(), 2);
    assert!(now.contains("headersHelper") && now.contains("run-mcp"));
    let toml = fs::read_to_string(&codex).unwrap();
    assert!(
        toml.contains(&locked)
            && toml.contains("enabled=false")
            && toml.contains("http_headers_helper")
    );
    assert_eq!(toml.matches(&marker).count(), 1);
    let json = fs::read_to_string(&agy).unwrap();
    assert!(json.contains(&arg) && json.contains("run-mcp"));
    assert_eq!(json.matches(&marker).count(), 1);
    assert_eq!(
        fs::read(config.join("skills/common/tool")).unwrap(),
        b"same asset"
    );
    assert!(!config.join("skills/drift").exists());
    for (path, bytes) in before {
        if !path.is_dir() && path != f.target && path != codex && path != agy && !path.is_symlink()
        {
            assert!(fs::read(path).unwrap() == bytes)
        }
    }
    #[cfg(unix)]
    {
        assert!(fs::read_to_string(config.join("hub.toml"))
            .unwrap()
            .contains("external_sources"));
        assert!(!config.join("skills/external").exists());
        assert!(root.join(".claude/skills/dangling").is_symlink());
        assert!(fs::read_to_string(data.join("dangling-skills.json"))
            .unwrap()
            .contains("dangling"));
    }
    f.run(&["adopt"], 0);
    f.run(&["sync"], 0);
    assert!(!root.join(".claude/skills/unrelated").exists());
}

#[test]
fn adopt_distinct_overlays_and_rollback() {
    let f = Fixture::new();
    f.seed(&json!({"mcpServers":{"same":{"command":"one","env":{"A":"SYNTHETIC-a"}}}}));
    let codex = f.home.path().join("custom/config.toml");
    write(
        codex.clone(),
        "[mcp_servers.same]\ncommand='two'\n[mcp_servers.same.env]\nA='SYNTHETIC-b'\n",
    );
    f.run(&["adopt"], 0);
    f.run(&["sync", "--dry-run"], 0);
    let data = f.paths.data_dir();
    let snapshot: Value =
        serde_json::from_slice(&fs::read(data.join("applied-mcp.json")).unwrap()).unwrap();
    let variants = &snapshot["harnesses"];
    assert_eq!(variants["claude"]["same"]["command"], "one");
    assert_eq!(variants["codex"]["same"]["command"], "two");
    assert_ne!(
        variants["claude"]["same"]["secret_env"]["A"],
        variants["codex"]["same"]["secret_env"]["A"]
    );
    f.run(&["rollback"], 0);
    let text = fs::read_to_string(codex).unwrap();
    assert!(text.contains("<SET_IN_MCP_CONFIG>") && !text.contains("SYNTHETIC"));
}

#[test]
fn adopt_refuses_credential_conflict_before_config_or_takeover() {
    let f = Fixture::new();
    f.seed(&json!({"mcpServers":{"demo":{"command":"one","env":{"A":"SYNTHETIC-a"}}}}));
    use hub_secrets::{FileSecretStore, SecretStore, SecretValue};
    FileSecretStore::open(&f.paths)
        .unwrap()
        .set("secret://demo/A", SecretValue::new("SYNTHETIC-b").unwrap())
        .unwrap();
    let before = contents(f.home.path());
    f.run(&["adopt", "--dry-run"], 0);
    assert!(before == contents(f.home.path()));
    f.run(&["adopt"], 1);
    assert!(before == contents(f.home.path()));
}

#[test]
fn adopt_only_quarantine_keeps_entire_file_and_no_store_values() {
    let f = Fixture::new();
    let untouched = json!({"mcpServers":{
        "userInfo":{"type":"http","url":"https://user:SYNTHETIC@example.invalid/mcp"},
        "inline":{"command":"example","args":["--cookie","SYNTHETIC"],"env":{"A":"SYNTHETIC"}},
        "flag":{"command":"example","args":["--api-key=SYNTHETIC"]},
    }});
    f.seed(&untouched);
    let original = fs::read(&f.target).unwrap();
    assert_eq!(f.run(&["adopt"], 0).matches("QUARANTINED").count(), 3);
    assert!(original == fs::read(&f.target).unwrap());
    assert!(!f.paths.data_dir().join("secrets.json").exists());
    assert!(!f.paths.data_dir().join("backups").exists());
}

#[test]
fn adopt_oversized_second_journal_prevents_extraction() {
    let f = Fixture::new();
    f.seed(&json!({"mcpServers":{"small":{"command":"example","env":{"A":"SYNTHETIC"}}}}));
    let path = f.home.path().join(".gemini/config/mcp_config.json");
    write(
        path.clone(),
        &json!({"mcpServers":{"large":{"command":"example","args":[".".repeat(4*1024*1024)]}}})
            .to_string(),
    );
    let original = fs::read(&f.target).unwrap();
    assert!(f.run(&["adopt"], 1).contains("8 MiB"));
    assert!(!f.paths.config_dir().exists());
    assert!(!f.paths.data_dir().join("secrets.json").exists());
    assert!(fs::read(&f.target).unwrap() == original);
}

#[cfg(unix)]
#[test]
fn adopt_refuses_insecure_store_before_config_or_takeover() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    f.seed(&json!({"mcpServers":{"demo":{"command":"one","env":{"A":"SYNTHETIC"}}}}));
    f.paths.create_data_dir().unwrap();
    let file = f.paths.data_dir().join("secrets.json");
    fs::write(&file, "{}").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let original = fs::read(&f.target).unwrap();
    f.run(&["adopt"], 1);
    assert!(fs::read(&f.target).unwrap() == original);
    assert!(!f.paths.config_dir().exists());
    assert_eq!(fs::read(file).unwrap(), b"{}");
}

#[cfg(unix)]
#[test]
fn adopt_fences_mount_before_lock_and_refuses_nested_links() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let root = fs::canonicalize(f.home.path()).unwrap();
    let mount = root.join("kit");
    write(mount.join("example/SKILL.md"), "body");
    let link = root.join(".claude/skills/example");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    symlink(mount.join("example"), &link).unwrap();
    let before = contents(&root);
    f.run(
        &["adopt", "--data-dir", mount.join("data").to_str().unwrap()],
        1,
    );
    assert!(before == contents(&root));
    symlink(root.join("kit"), mount.join("example/nested")).unwrap();
    let before = contents(&root);
    f.run(&["adopt"], 1);
    assert!(before == contents(&root));
}

#[test]
fn adopt_byte_drift_in_assets_or_line_endings_blocks_merge() {
    let f = Fixture::new();
    let root = f.home.path();
    for (dir, md, asset) in [
        (".claude", "line\n", "first"),
        (".agents", "line\r\n", "second"),
    ] {
        write(root.join(dir).join("skills/endings/SKILL.md"), md);
        write(root.join(dir).join("skills/assets/SKILL.md"), "body");
        write(root.join(dir).join("skills/assets/tool"), asset);
    }
    assert_eq!(f.run(&["adopt"], 0).matches("Drift in").count(), 2);
    assert!(!f.paths.config_dir().join("skills").exists());
}

#[path = "adopt_r1.rs"]
mod round_one;

// The link payload and canonical path can spell the same directory
// differently. Require the exact canonical spelling on disk, not just
// Path equality, which ignores interior "." components on Unix.
#[test]
fn adopt_external_link_uses_canonical_source_through_rollback() {
    use hub_core::{
        config::{Config, Kind},
        skills::linker::{Link, Tier},
        state::{HarnessId, Ledger},
    };
    let f = Fixture::new();
    f.run(&["init"], 0);
    let hub = f.paths.config_dir().join("hub.toml");
    write(
        hub.clone(),
        "schema_version=1\nenabled_harnesses=['claude']\n",
    );
    let root = fs::canonicalize(f.home.path()).unwrap();
    let source = root.join("kit/skills/demo");
    write(source.join("SKILL.md"), "external body");
    let source = fs::canonicalize(source).unwrap();
    let dest = root.join(".claude/skills/demo");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    // Windows read_link normally returns the DOS spelling of a junction.
    // On Unix exercise the same ingestion boundary with an interior dot.
    #[cfg(windows)]
    let tier = Tier::Junction;
    #[cfg(unix)]
    let tier = Tier::Symlink;
    Link {
        source: root.join("kit/./skills/demo"),
        tier: tier.clone(),
    }
    .install(&dest)
    .unwrap();
    assert_eq!(fs::canonicalize(&dest).unwrap(), source);
    let check_claim = || {
        let ledger: Ledger =
            serde_json::from_slice(&fs::read(f.paths.data_dir().join("state.json")).unwrap())
                .unwrap();
        let link = &ledger.skills.links[&HarnessId::Claude]["demo"];
        assert_eq!(link.tier, tier);
        assert_eq!(link.source.as_os_str(), source.as_os_str());
        link.verify(&dest).unwrap();
    };
    f.run(&["adopt", "--dry-run"], 0);
    f.run(&["adopt"], 0);
    check_claim();
    let adopted = fs::read_to_string(&hub).unwrap();
    let mut config = Config::parse(Kind::Hub, &adopted).unwrap();
    assert_eq!(
        config.document()["skills"]["external_sources"][0]["path"].as_str(),
        source.parent().unwrap().to_str()
    );
    f.run(&["status"], 0);
    f.run(&["sync", "--dry-run"], 0);
    config
        .edit(|doc| {
            doc["skills"]["overrides"]["demo"]["harnesses"]
                .as_array_mut()
                .unwrap()
                .clear()
        })
        .unwrap();
    write(hub.clone(), &config.document().to_string());
    f.run(&["sync"], 0);
    assert!(fs::symlink_metadata(&dest).is_err());
    f.run(&["rollback"], 0);
    check_claim();
    write(hub, &adopted);
    f.run(&["status"], 0);
    assert_eq!(fs::read(source.join("SKILL.md")).unwrap(), b"external body");
}
