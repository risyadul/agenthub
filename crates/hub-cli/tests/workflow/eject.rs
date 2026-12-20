use super::*;
use hub_adapters::{CodexAdapter, HarnessAdapter};
use hub_core::state::Store;
use std::path::Path;

const ALL: &str = "schema_version=1\nenabled_harnesses=['claude','codex','antigravity']";
const SERVERS: &str = r#"command='runner'
args=['serve']
cwd='work'
env={MODE='test'}
secret_env={FIRST='secret://demo/one',SECOND='env://SECOND'}
[servers.remote]
url='https://example.invalid/mcp'
headers={Accept='application/json'}
secret_headers={Authorization='secret://demo/one',Other='env://SECOND'}
[servers.direct]
command='direct'"#;

fn canary(kind: &str) -> String {
    format!("SYNTHETIC_{kind}_{}", std::process::id())
}

fn targets(f: &Fixture) -> [PathBuf; 3] {
    [
        f.target.clone(),
        f.home.path().join("custom/config.toml"),
        f.home.path().join(".gemini/config/mcp_config.json"),
    ]
}
fn synced(skills: bool) -> Fixture {
    let f = Fixture::new();
    f.configure(SERVERS);
    fs::write(f.paths.config_dir().join("hub.toml"), ALL).unwrap();
    f.with_stdin(
        &["secret", "set", "demo/one"],
        0,
        canary("stored").as_bytes(),
    );
    if skills {
        let source = f.paths.config_dir().join("skills/guide");
        fs::create_dir_all(source.join("sub")).unwrap();
        fs::write(source.join("SKILL.md"), "instructions").unwrap();
        fs::write(source.join("sub/file"), [0, 1, 2]).unwrap();
    }
    f.seed(&json!({"projects":{"keep":true},"mcpServers":{"foreign":{"command":"other"}}}));
    let [_, codex, agy] = targets(&f);
    for path in [&codex, &agy] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
    }
    // Use a user-owned file even with elevated Windows test tokens.
    for (path, raw) in [
        (
            &codex,
            "# preserved\n[mcp_servers.node_repl]\ncommand = 'keep' # comment\n",
        ),
        (&agy, r#"{"mcpServers":{"foreign":{"command":"other"}}}"#),
    ] {
        hub_core::fs::CasFileWriter::default()
            .update(path, |_| Ok(raw.as_bytes().to_vec()))
            .unwrap();
    }
    f.run(&["sync"], 0);
    fs::write(
        f.paths.config_dir().join("mcp.toml"),
        "schema_version=1\n[servers.staged]\ncommand='skip'\n[servers.demo]\ncommand='pending'",
    )
    .unwrap();
    f
}

fn clean_tree(root: &Path, allowed: &[PathBuf]) {
    for item in fs::read_dir(root).unwrap() {
        let path = item.unwrap().path();
        if path.is_symlink() {
            continue;
        }
        if path.is_dir() {
            clean_tree(&path, allowed);
            continue;
        }
        let bytes = fs::read(&path).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains(&canary("ambient")));
        if path.file_name().unwrap() != "secrets.json"
            && !allowed
                .iter()
                .any(|p| p.canonicalize().unwrap() == path.canonicalize().unwrap())
        {
            assert!(!text.contains(&canary("stored")));
        }
        assert!(!path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".agenthub-tmp-"));
    }
}

fn native(f: &Fixture) -> [Value; 3] {
    let [_, toml, agy] = targets(f);
    let raw = fs::read_to_string(toml).unwrap();
    assert!(raw.starts_with("# preserved\n[mcp_servers.node_repl]\ncommand = 'keep' # comment\n"));
    let codex = json!(CodexAdapter.read_entries(Some(raw.as_bytes())).unwrap());
    let claude = f.document();
    assert_eq!(claude["projects"]["keep"], true);
    let agy: Value = serde_json::from_slice(&fs::read(agy).unwrap()).unwrap();
    assert!(agy["mcpServers"].get("remote").is_none());
    for doc in [&claude, &agy] {
        assert_eq!(doc["mcpServers"]["foreign"]["command"], "other");
    }
    let result = [
        claude["mcpServers"].clone(),
        codex,
        agy["mcpServers"].clone(),
    ];
    for doc in &result {
        for marker in [
            "agenthub",
            "run-mcp",
            "mcp-headers",
            "staged",
            "pending",
            "secret://",
            "env://",
        ] {
            assert!(!doc.to_string().contains(marker));
        }
        assert_eq!(doc["demo"]["command"], "runner");
        assert_eq!(doc["demo"]["args"], json!(["serve"]));
        assert_eq!(doc["demo"]["env"]["MODE"], "test");
        assert_eq!(doc["demo"]["cwd"], "work");
        assert_eq!(doc["direct"]["command"], "direct");
    }
    let store = Store::open(&f.paths).unwrap();
    assert!(store
        .ledger
        .targets
        .values()
        .all(|o| o.keys.is_empty() && o.choices.is_empty()));
    let snapshot = store.applied_snapshot().unwrap().unwrap();
    assert!(snapshot.servers.is_empty() && snapshot.harnesses.values().all(|m| m.is_empty()));
    result
}

#[test]
fn all_harnesses_preserve_native_fields_and_copy_skills() {
    let f = synced(true);
    let [_, codex, agy] = targets(&f);
    let text = fs::read_to_string(&codex).unwrap().replace(
        "[mcp_servers.demo]",
        "[mcp_servers.demo]\nenabled = false # toggle",
    );
    fs::write(&codex, text).unwrap();
    let mut config: Value = serde_json::from_slice(&fs::read(&agy).unwrap()).unwrap();
    config["mcpServers"]["demo"]["disabled"] = true.into();
    fs::write(agy, config.to_string()).unwrap();
    let out = f.run(
        &[
            "eject",
            "--all",
            "--secrets",
            "env-placeholders",
            "--copy-skills",
        ],
        0,
    );
    assert!(out.contains("GUI") && out.contains("process environment"));
    let [claude, codex, agy] = native(&f);
    assert_eq!(claude["demo"]["env"]["FIRST"], "${FIRST}");
    assert_eq!(claude["remote"]["headers"]["Authorization"], "${one}");
    assert_eq!(claude["remote"]["headers"]["Other"], "${SECOND}");
    assert_eq!(codex["demo"]["env_vars"], json!(["FIRST", "SECOND"]));
    assert_eq!(
        codex["remote"]["env_http_headers"],
        json!({"Authorization":"one","Other":"SECOND"})
    );
    assert_eq!(
        codex["remote"]["http_headers"]["Accept"],
        "application/json"
    );
    assert_eq!(codex["demo"]["enabled"], false);
    assert_eq!(agy["demo"]["disabled"], true);
    assert_eq!(agy["demo"]["env"]["FIRST"], "<SET_IN_MCP_CONFIG>");
    assert!(Store::open(&f.paths).unwrap().ledger.skills.empty());
    for dir in [".claude/skills", ".agents/skills", ".gemini/config/skills"] {
        let copy = f.home.path().join(dir).join("guide");
        assert!(copy.is_dir() && !copy.is_symlink());
        assert_eq!(fs::read(copy.join("sub/file")).unwrap(), [0, 1, 2]);
    }
    clean_tree(f.home.path(), &[]);
    for _ in 0..4 {
        f.run(&["rollback"], 0);
    }
    assert!(!Store::open(&f.paths).unwrap().ledger.skills.empty());
    for file in targets(&f) {
        assert!(fs::read_to_string(file).unwrap().contains("run-mcp"));
    }
}

#[test]
fn single_server_uses_applied_assignment_and_omit_keeps_public_fields() {
    let f = synced(false);
    f.run(&["eject", "staged"], 1);
    f.run(&["eject", "demo", "--antigravity-inherit-env"], 0);
    let [_, _, agy] = targets(&f);
    let doc: Value = serde_json::from_slice(&fs::read(agy).unwrap()).unwrap();
    assert_eq!(doc["mcpServers"]["demo"]["env"], json!({"MODE":"test"}));
    assert!(f.document()["mcpServers"]["remote"]["headersHelper"].is_string());
    assert!(Store::open(&f.paths)
        .unwrap()
        .ledger
        .targets
        .values()
        .all(|o| !o.keys.contains_key("demo") && o.keys.contains_key("direct")));
    f.run(&["eject", "--all", "--secrets", "omit"], 0);
    let [claude, codex, _] = native(&f);
    assert_eq!(
        claude["remote"]["headers"],
        json!({"Accept":"application/json"})
    );
    assert!(codex["remote"].get("env_http_headers").is_none());
    clean_tree(f.home.path(), &[]);
}

fn broaden(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
    }
    #[cfg(windows)]
    {
        let path = path.canonicalize().unwrap();
        let bytes = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        hub_core::permissions::inherited_fixture(&path).unwrap();
        fs::write(&path, bytes).unwrap();
    }
    assert!(assert_private_file(path).is_err());
}

fn confirmed(f: &Fixture, command: &[&str], code: i32) {
    let out = f
        .command(command)
        .env("SECOND", canary("ambient"))
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!text.contains("SYNTHETIC"));
    assert!(text.contains("backups"));
    assert_eq!(out.status.code(), Some(code), "{text}");
}

#[test]
fn plaintext_eject_preflights_all_files_and_never_persists_ambient_values() {
    let f = synced(false);
    let paths = targets(&f);
    for path in &paths {
        broaden(path);
    }
    let args = [
        "eject",
        "--all",
        "--secrets",
        "materialize-plaintext",
        "--antigravity-inherit-env",
        "--confirm-plaintext",
    ];
    confirmed(&f, &args[..5], 2);
    confirmed(&f, &[&args[..4], &args[5..]].concat(), 1);
    clean_tree(f.home.path(), &[]);
    let alias = f.home.path().join("alias");
    fs::hard_link(&paths[2], &alias).unwrap();
    confirmed(&f, &args, 1);
    clean_tree(f.home.path(), &[]);
    fs::remove_file(alias).unwrap();
    confirmed(&f, &args, 0);
    let [claude, codex, agy] = native(&f);
    for doc in [&claude, &codex, &agy] {
        assert!(doc["demo"]["env"]["FIRST"] == canary("stored"));
    }
    assert_eq!(claude["demo"]["env"]["SECOND"], "${SECOND}");
    assert_eq!(codex["demo"]["env_vars"], json!(["SECOND"]));
    assert!(agy["demo"]["env"].get("SECOND").is_none());
    assert!(codex["remote"]["http_headers"]["Authorization"] == canary("stored"));
    assert_eq!(codex["remote"]["env_http_headers"]["Other"], "SECOND");
    for path in &paths {
        assert_private_file(path).unwrap();
    }
    clean_tree(f.home.path(), &paths);
    for _ in 0..3 {
        f.run(&["rollback"], 0);
    }
    clean_tree(f.home.path(), &[]);
}

#[test]
fn takeover_requires_confirmation_private_replacement_and_bound_backup() {
    let f = Fixture::new();
    f.configure("command='new'");
    f.seed(&json!({"mcpServers":{"demo":{"command":"old","env":{"FIRST":canary("stored"),"SECOND":"env://SECOND"}}}}));
    f.run(&["sync", "--collision", "demo=takeover"], 0);
    broaden(&f.target);
    let args = [
        "rollback",
        "--secrets",
        "materialize-plaintext",
        "--confirm-plaintext",
    ];
    confirmed(&f, &args[..3], 2);
    let alias = f.home.path().join("alias");
    fs::hard_link(&f.target, &alias).unwrap();
    confirmed(&f, &args, 1);
    clean_tree(f.home.path(), &[]);
    fs::remove_file(alias).unwrap();
    confirmed(&f, &args, 0);
    assert_private_file(&f.target).unwrap();
    let doc = f.document();
    assert!(doc["mcpServers"]["demo"]["env"]["FIRST"] == canary("stored"));
    assert_eq!(doc["mcpServers"]["demo"]["env"]["SECOND"], "${SECOND}");
    clean_tree(f.home.path(), std::slice::from_ref(&f.target));
}

#[test]
fn codex_takeover_replays_placeholder_layout_before_filling_headers() {
    let f = Fixture::new();
    f.configure("url='https://example.invalid/mcp'\n[servers.second]\ncommand='new'");
    fs::write(
        f.paths.config_dir().join("hub.toml"),
        "schema_version=1\nenabled_harnesses=['codex']",
    )
    .unwrap();
    let path = targets(&f)[1].clone();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let second = "[mcp_servers.second]\ncommand  = 'prior'\ntool_timeout_sec = 15 # keep\n";
    let raw=format!("[mcp_servers.demo]\nurl='https://example.invalid/mcp'\nhttp_headers={{First='{}',Other='env://SECOND'}}\n{second}",canary("stored"));
    hub_core::fs::CasFileWriter::default()
        .update(&path, |_| Ok(raw.as_bytes().to_vec()))
        .unwrap();
    f.run(
        &[
            "sync",
            "--collision",
            "demo=takeover",
            "--collision",
            "second=takeover",
        ],
        0,
    );
    broaden(&path);
    confirmed(
        &f,
        &[
            "rollback",
            "--secrets",
            "materialize-plaintext",
            "--confirm-plaintext",
        ],
        0,
    );
    let restored = fs::read_to_string(&path).unwrap();
    assert!(restored.ends_with(second));
    let entries = CodexAdapter
        .read_entries(Some(restored.as_bytes()))
        .unwrap();
    assert!(entries["demo"]["http_headers"]["First"] == canary("stored"));
    assert_eq!(entries["demo"]["env_http_headers"]["Other"], "SECOND");
    assert_private_file(&path).unwrap();
    clean_tree(f.home.path(), &[path]);
}

#[cfg(unix)]
#[test]
fn redirected_skill_content_blocks_the_entire_plan() {
    let f = synced(true);
    let path = f.paths.config_dir().join("skills/guide/sub/file");
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(f.paths.data_dir().join("secrets.json"), path).unwrap();
    f.run(&["eject", "--all", "--copy-skills"], 1);
    for path in targets(&f) {
        assert!(fs::read_to_string(path).unwrap().contains("run-mcp"));
    }
    assert!(!Store::open(&f.paths).unwrap().ledger.skills.empty());
    clean_tree(f.home.path(), &[]);
}

#[test]
fn skill_copy_rejects_hard_linked_files_before_detach() {
    let f = synced(true);
    let source = f.paths.config_dir().join("skills/guide");
    fs::hard_link(
        f.paths.data_dir().join("secrets.json"),
        source.join("unexpected"),
    )
    .unwrap();
    f.run(&["eject", "--all", "--copy-skills"], 1);
    assert!(f.document()["mcpServers"]["demo"]["args"][0] == "run-mcp");
    fs::remove_file(source.join("unexpected")).unwrap();
    clean_tree(f.home.path(), &[]);
}

#[test]
fn cannot_detach_drift_or_reclaim_an_edited_standalone_entry() {
    let f = Fixture::new();
    f.configure("command='old'\nsecret_env={FIRST='env://SECOND'}");
    f.run(&["sync"], 0);
    let original = f.document();
    let changed = json!({"mcpServers":{"demo":{"command":"external"}}});
    f.seed(&changed);
    f.run(&["eject", "--all"], 1);
    assert_eq!(f.document(), changed);
    f.seed(&original);
    f.run(&["eject", "demo"], 0);
    assert_eq!(
        f.document()["mcpServers"]["demo"]["env"]["FIRST"],
        "${SECOND}"
    );
    f.seed(&changed);
    f.run(&["rollback"], 1);
    assert_eq!(f.document(), changed);
}
