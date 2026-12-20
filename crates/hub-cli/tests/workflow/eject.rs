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
            assert!(!text.contains("SYNTHETIC"));
        }
        assert!(!path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".agenthub-tmp-"));
    }
}

#[test]
fn adopt_sync_eject_round_trip() {
    let f = Fixture::new();
    let root = fs::canonicalize(f.home.path()).unwrap();
    let paths = targets(&f);
    let input = canary("input");
    let header = canary("header");
    let foreign = r#""foreign" : { "command":"other",  "custom":true }"#;
    let comment = "# preserved\r\n[mcp_servers.node_repl]\r\ncommand = 'keep' # app-owned\r\n";
    let local = json!({"command":"runner","args":["serve"],"env":{"INPUT":input}});
    let remote =
        json!({"type":"http","url":"https://example.invalid/mcp","headers":{"X-Api-Key":header}});
    let cloud = json!({"serverUrl":"https://example.invalid/native"});
    let claude = format!(
        r#"{{"projects":{{"keep":true}},"mcpServers":{{{foreign},"demo":{local},"remote":{remote}}}}}"#
    );
    let codex = format!(
        "{comment}[mcp_servers.demo]\r\ncommand='runner'\r\nargs=['serve']\r\n\
         enabled=false\r\nenv={{INPUT='{input}'}}\r\n\
         [mcp_servers.remote]\r\nurl='https://example.invalid/mcp'\r\n\
         http_headers={{X-Api-Key='{header}'}}\r\n"
    );
    let agy = format!(r#"{{"mcpServers":{{{foreign},"demo":{local},"native":{cloud}}}}}"#);
    for (path, text) in paths.iter().zip([claude, codex, agy]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        hub_core::fs::CasFileWriter::default()
            .update(path, |_| Ok(text.as_bytes().to_vec()))
            .unwrap();
    }
    // Adoption tracks existing native directories as managed copies. Sync
    // also projects a hub-only skill, exercising link conversion on eject.
    let roots =
        [".claude/skills", ".agents/skills", ".gemini/config/skills"].map(|dir| root.join(dir));
    for dir in &roots {
        fs::create_dir_all(dir.join("imported")).unwrap();
        fs::write(dir.join("imported/SKILL.md"), "imported body").unwrap();
    }
    f.run(&["adopt"], 0);
    let private = f.paths.data_dir().join("secrets.json");
    assert_private_file(&private).unwrap();
    let secrets: Value = serde_json::from_slice(&fs::read(&private).unwrap()).unwrap();
    assert!(secrets["secret://demo/INPUT"] == input);
    assert!(secrets["secret://remote/X-Api-Key"] == header);
    let config = f.paths.config_dir();
    assert!(fs::read_to_string(config.join("mcp.toml"))
        .unwrap()
        .contains("secret://remote/X-Api-Key"));
    assert_eq!(
        fs::read(config.join("skills/imported/SKILL.md")).unwrap(),
        b"imported body"
    );
    clean_tree(&root, &[]);
    let linked = config.join("skills/linked");
    fs::create_dir(&linked).unwrap();
    fs::write(linked.join("SKILL.md"), "linked body").unwrap();
    f.run(&["sync"], 0);
    clean_tree(&root, &[]);
    let managed = {
        let store = Store::open(&f.paths).unwrap();
        assert_eq!(store.ledger.skills.links.len(), 3);
        for links in store.ledger.skills.links.values() {
            assert!(links.contains_key("linked") && links.contains_key("imported"));
        }
        store.ledger
    };
    let wrapped = paths
        .each_ref()
        .map(|file| fs::read_to_string(file).unwrap());
    for (i, raw) in wrapped.iter().enumerate() {
        assert!(raw.contains("run-mcp"));
        if i < 2 {
            assert!(raw.contains("mcp-headers"));
        }
    }
    #[cfg(unix)]
    for dir in &roots {
        assert!(dir.join("linked").is_symlink());
    }
    f.run(
        &[
            "eject",
            "--all",
            "--secrets",
            "env-placeholders",
            "--copy-skills",
        ],
        0,
    );
    clean_tree(&root, &[]);
    for (path, adapter) in paths.iter().zip(hub_adapters::ADAPTERS) {
        let raw = fs::read_to_string(path).unwrap();
        for marker in ["agenthub", "run-mcp", "mcp-headers", "secret://", "env://"] {
            assert!(!raw.contains(marker));
        }
        let entries = adapter.read_entries(Some(raw.as_bytes())).unwrap();
        let demo = &entries["demo"];
        assert_eq!(demo["command"], "runner");
        assert_eq!(demo["args"], json!(["serve"]));
        use hub_adapters::HarnessId;
        if adapter.id() != HarnessId::Antigravity {
            assert_eq!(entries["remote"]["url"], remote["url"]);
        }
        if adapter.id() != HarnessId::Codex {
            assert!(raw.contains(foreign));
        }
        match adapter.id() {
            HarnessId::Claude => {
                assert!(demo["env"]["INPUT"] == "${INPUT}");
                assert!(entries["remote"]["headers"]["X-Api-Key"] == "${X_Api_Key}");
            }
            HarnessId::Codex => {
                assert!(raw.starts_with(comment));
                assert_eq!(demo["enabled"], false);
                assert_eq!(demo["env_vars"], json!(["INPUT"]));
                assert!(entries["remote"]["env_http_headers"]["X-Api-Key"] == "X_Api_Key");
            }
            HarnessId::Antigravity => {
                assert!(demo["env"]["INPUT"] == "<SET_IN_MCP_CONFIG>");
                assert_eq!(entries["native"]["serverUrl"], cloud["serverUrl"]);
            }
        }
    }
    for dir in &roots {
        for name in ["linked", "imported"] {
            let copy = dir.join(name);
            // direct rejects symlinks and Windows junctions in every component.
            hub_core::skills::direct(&copy).unwrap();
            assert_eq!(
                fs::read_to_string(copy.join("SKILL.md")).unwrap(),
                format!("{name} body")
            );
        }
    }
    {
        let store = Store::open(&f.paths).unwrap();
        assert!(store
            .ledger
            .targets
            .values()
            .all(|o| o.keys.is_empty() && o.choices.is_empty()));
        assert!(store.ledger.skills.empty());
        assert_eq!(store.ledger.active.len(), managed.active.len() + 4);
        assert!(store
            .applied_snapshot()
            .unwrap()
            .unwrap()
            .harnesses
            .values()
            .all(|h| h.is_empty()));
    }
    f.check_storage();
    for _ in 0..4 {
        f.run(&["rollback"], 0);
    }
    {
        let store = Store::open(&f.paths).unwrap();
        assert!(store.ledger.targets == managed.targets && store.ledger.skills == managed.skills);
        assert_eq!(store.ledger.active, managed.active);
    }
    for ((file, prior), adapter) in paths.iter().zip(wrapped).zip(hub_adapters::ADAPTERS) {
        let restored = fs::read(file).unwrap();
        assert!(
            adapter.read_entries(Some(&restored)).unwrap()
                == adapter.read_entries(Some(prior.as_bytes())).unwrap()
        );
    }
    f.run(&["sync", "--dry-run"], 0);
    f.check_storage();
    clean_tree(&root, &[]);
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
fn single_server_uses_applied_assignment_and_inherits_antigravity_environment() {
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
    clean_tree(f.home.path(), &[]);
}

#[test]
fn r1_block_001_omit_removes_secret_servers_and_rolls_back_mixed_targets() {
    let f = synced(false);
    let paths = targets(&f);
    let before = paths.each_ref().map(|p| fs::read(p).unwrap());
    f.run(&["eject", "--all", "--secrets", "omit"], 0);
    for (path, adapter) in paths.iter().zip(hub_adapters::ADAPTERS) {
        let raw = fs::read(path).unwrap();
        let entries = adapter.read_entries(Some(&raw)).unwrap();
        assert!(!entries.contains_key("demo") && !entries.contains_key("remote"));
        assert_eq!(entries["direct"]["command"], "direct");
        if adapter.id() == hub_adapters::HarnessId::Codex {
            assert_eq!(entries["node_repl"]["command"], "keep");
            assert!(String::from_utf8(raw).unwrap().contains("# comment"));
        } else {
            assert_eq!(entries["foreign"]["command"], "other");
        }
    }
    {
        let store = Store::open(&f.paths).unwrap();
        assert!(store.ledger.targets.values().all(|o| o.keys.is_empty()));
        let snapshot = store.applied_snapshot().unwrap().unwrap();
        assert!(snapshot.servers.is_empty() && snapshot.harnesses.values().all(|m| m.is_empty()));
        for tx in store.ledger.active.iter().rev().take(3) {
            let journal = store.journal(tx).unwrap();
            assert!(journal.detached.keys().eq(["direct"]));
            assert!(journal.runtime_before["demo"].has_secrets());
        }
    }
    clean_tree(f.home.path(), &[]);
    for _ in 0..3 {
        f.run(&["rollback"], 0);
    }
    for ((path, original), adapter) in paths.iter().zip(before).zip(hub_adapters::ADAPTERS) {
        let restored = fs::read(path).unwrap();
        assert_eq!(
            adapter.read_entries(Some(&restored)).unwrap(),
            adapter.read_entries(Some(&original)).unwrap()
        );
        if adapter.id() == hub_adapters::HarnessId::Codex {
            assert_eq!(restored, original);
        }
    }
    assert!(Store::open(&f.paths)
        .unwrap()
        .applied_snapshot()
        .unwrap()
        .unwrap()
        .servers["demo"]
        .has_secrets());
}

#[test]
fn r1_block_001_single_omission_requires_absence_before_rollback() {
    let f = Fixture::new();
    f.configure("command='runner'\nsecret_env={FIRST='env://FIRST'}");
    f.run(&["sync"], 0);
    let wrapped = f.document();
    f.run(&["eject", "demo", "--secrets", "omit"], 0);
    let omitted = f.document();
    assert!(omitted["mcpServers"].get("demo").is_none());
    for name in ["demo", "Demo"] {
        let external = json!({"mcpServers":{(name):{"command":"external"}}});
        f.seed(&external);
        f.run(&["rollback"], 1);
        assert_eq!(f.document(), external);
    }
    f.seed(&omitted);
    f.run(&["rollback"], 0);
    assert_eq!(f.document(), wrapped);
}

#[test]
fn r1_block_002_normalizes_only_synthesized_names_and_restores_helpers() {
    let f = Fixture::new();
    f.configure("url='https://example.invalid/mcp'\nsecret_headers={X-First='secret://demo/first-name',Other='secret://demo/2nd-name',Explicit='env://EXPLICIT'}");
    fs::write(f.paths.config_dir().join("hub.toml"), ALL).unwrap();
    f.run(&["sync"], 0);
    let codex = targets(&f)[1].clone();
    let before = fs::read(&codex).unwrap();
    let original = f.document();
    f.run(&["eject", "--all", "--secrets", "env-placeholders"], 0);
    let entries = CodexAdapter
        .read_entries(Some(&fs::read(&codex).unwrap()))
        .unwrap();
    assert_eq!(
        entries["demo"]["env_http_headers"],
        json!({"X-First":"first_name","Other":"_2nd_name","Explicit":"EXPLICIT"})
    );
    assert_eq!(
        f.document()["mcpServers"]["demo"]["headers"],
        json!({"X-First":"${first_name}","Other":"${_2nd_name}","Explicit":"${EXPLICIT}"})
    );
    for _ in 0..2 {
        f.run(&["rollback"], 0);
    }
    assert_eq!(fs::read(codex).unwrap(), before);
    assert_eq!(f.document(), original);
}

#[test]
fn r1_block_002_claude_can_template_a_nonportable_stdio_key() {
    let f = Fixture::new();
    f.configure("command='runner'\nsecret_env={'9-key'='secret://demo/1-source'}");
    f.run(&["sync"], 0);
    f.run(&["eject", "demo"], 0);
    assert_eq!(
        f.document()["mcpServers"]["demo"]["env"]["9-key"],
        "${_1_source}"
    );
}

#[test]
fn r1_warn_001_exclusions_detach_and_rollback_without_harness_writes() {
    let f = Fixture::new();
    f.configure("command='runner'\n[servers.other]\ncommand='second'");
    f.seed(&json!({"mcpServers":{"demo":{"command":"external"},"other":{"command":"another"}}}));
    f.run(
        &[
            "sync",
            "--collision",
            "demo=exclude",
            "--collision",
            "other=exclude",
        ],
        0,
    );
    let choices = || {
        Store::open(&f.paths).unwrap().ledger.targets[&f.target]
            .choices
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };
    let original = choices();
    assert_eq!(original, ["demo", "other"]);
    let raw = br#"{"mcpServers":  {"demo":{"command":"external"}, "other":{"command":"another"}}}"#;
    fs::write(&f.target, raw).unwrap();
    f.run(&["eject", "DeMo"], 0);
    assert_eq!(choices(), ["other"]);
    assert_eq!(fs::read(&f.target).unwrap(), raw);
    f.run(&["rollback"], 0);
    assert_eq!(choices(), original);
    assert_eq!(fs::read(&f.target).unwrap(), raw);
    fs::remove_file(&f.target).unwrap();
    f.run(&["eject", "--all"], 0);
    assert!(choices().is_empty() && !f.target.exists());
    f.run(&["rollback"], 0);
    assert_eq!(choices(), original);
    assert!(!f.target.exists());
}

#[test]
fn r1_warn_001_clear_exclusions_alongside_synced_entries() {
    let f = Fixture::new();
    f.configure("command='runner'\n[servers.other]\ncommand='second'");
    f.seed(&json!({"mcpServers":{"demo":{"command":"external"}}}));
    f.run(&["sync", "--collision", "demo=exclude"], 0);
    let ownership = || Store::open(&f.paths).unwrap().ledger.targets[&f.target].clone();
    let before = ownership();
    f.run(&["eject", "--all"], 0);
    assert!(ownership() == Default::default());
    assert_eq!(f.document()["mcpServers"]["demo"]["command"], "external");
    f.run(&["rollback"], 0);
    assert!(ownership() == before);
}

#[test]
fn r1_warn_002_codex_can_reclaim_native_environment_references() {
    let f = Fixture::new();
    f.configure("command='runner'\nsecret_env={FIRST='secret://demo/first'}\n[servers.remote]\nurl='https://example.invalid/mcp'\nsecret_headers={Other='env://SECOND'}");
    fs::write(
        f.paths.config_dir().join("hub.toml"),
        "schema_version=1\nenabled_harnesses=['codex']",
    )
    .unwrap();
    let codex = targets(&f)[1].clone();
    f.run(&["sync"], 0);
    f.run(&["eject", "--all", "--secrets", "env-placeholders"], 0);
    let native = fs::read(&codex).unwrap();
    let entries = CodexAdapter.read_entries(Some(&native)).unwrap();
    assert_eq!(entries["demo"]["env_vars"], json!(["FIRST"]));
    assert_eq!(
        entries["remote"]["env_http_headers"],
        json!({"Other":"SECOND"})
    );
    f.run(
        &[
            "sync",
            "--collision",
            "demo=takeover",
            "--collision",
            "remote=takeover",
        ],
        0,
    );
    let managed = fs::read_to_string(&codex).unwrap();
    assert!(managed.contains("run-mcp") && managed.contains("mcp-headers"));
    f.run(&["rollback"], 0);
    assert_eq!(fs::read(codex).unwrap(), native);
    clean_tree(f.home.path(), &[]);
}

#[test]
fn r1_info_001_non_takeover_plaintext_rollback_has_empty_stdout() {
    let f = Fixture::new();
    f.configure("command='runner'");
    f.run(&["sync"], 0);
    let before = f.document();
    let out = f
        .command(&[
            "rollback",
            "--secrets",
            "materialize-plaintext",
            "--confirm-plaintext",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("No plaintext takeover"));
    assert!(out.stdout.is_empty());
    assert_eq!(f.document(), before);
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

fn confirmed(f: &Fixture, command: &[&str], code: i32) -> String {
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
    String::from_utf8(out.stdout).unwrap()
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
fn r1_info_001_codex_takeover_previews_final_fields_and_replays_placeholder_layout() {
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
    let diff = confirmed(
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
    assert!(diff.contains("env_http_headers"));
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
