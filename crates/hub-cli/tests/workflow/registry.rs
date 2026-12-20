use super::*;
use std::time::{Duration, SystemTime};

fn all_harnesses() -> Fixture {
    let f = Fixture::new();
    f.run(&["init"], 0);
    fs::write(
        f.paths.config_dir().join("hub.toml"),
        "schema_version=1\nenabled_harnesses=['claude','codex','antigravity']",
    )
    .unwrap();
    f
}

fn configure(f: &Fixture, body: &str) {
    fs::write(
        f.paths.config_dir().join("mcp.toml"),
        format!("schema_version=1\n[servers.github]\n{body}\n"),
    )
    .unwrap();
}

#[test]
fn three_harness_sync_sweeps_each_directory_and_rolls_back_in_order() {
    let f = all_harnesses();
    let codex = f.home.path().join("custom/config.toml");
    let agy = f.home.path().join(".gemini/config/mcp_config.json");
    let original = "# local settings\nmodel = 'fixture'\n";
    fs::create_dir_all(codex.parent().unwrap()).unwrap();
    fs::write(&codex, original).unwrap();
    configure(
        &f,
        "transport='http'\nurl='https://example.invalid/mcp'\nauth='oauth'\ntimeout_sec=45",
    );
    f.run(&["sync", "--dry-run"], 2);
    assert!(!agy.exists() && !f.target.exists());
    assert_eq!(fs::read_to_string(&codex).unwrap(), original);
    f.run(&["sync"], 0);
    let status: Value = serde_json::from_str(&f.run(&["status", "--json"], 0)).unwrap();
    let reports = status["harnesses"].as_array().unwrap();
    assert_eq!(reports.len(), 3);
    for (report, id) in reports.iter().zip(["claude", "codex", "antigravity"]) {
        assert_eq!(report["harness"], id);
        assert_eq!(report["clean"], true);
        assert_eq!(report["managed"], json!(["github"]));
    }
    assert_eq!(f.document()["mcpServers"]["github"]["timeout"], 45000);
    let toml = fs::read_to_string(&codex).unwrap();
    assert!(
        toml.starts_with(original)
            && toml.contains("startup_timeout_sec")
            && toml.contains("oauth")
    );
    let strict = || serde_json::from_str::<Value>(&fs::read_to_string(&agy).unwrap()).unwrap();
    assert_eq!(
        strict()["mcpServers"]["github"],
        json!({"serverUrl":"https://example.invalid/mcp","timeoutSeconds":45})
    );

    let backups = f.paths.data_dir().join("backups");
    let stale = [
        f.target.parent().unwrap(),
        codex.parent().unwrap(),
        agy.parent().unwrap(),
        f.paths.data_dir(),
        &backups,
    ]
    .map(|dir| {
        let path = dir.join(format!(
            ".agenthub-tmp-{}-0000000000000001",
            std::process::id()
        ));
        fs::File::create(&path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(7200))
            .unwrap();
        path
    });
    f.run(&["sync", "--dry-run"], 0);
    assert!(stale.iter().all(|p| p.exists()));
    f.run(&["sync"], 0);
    assert!(stale.iter().all(|p| !p.exists()));
    assert_eq!(ledger(&f)["active"].as_array().unwrap().len(), 3);
    f.run(&["rollback"], 0);
    assert_eq!(strict()["mcpServers"], json!({}));
    assert_eq!(fs::read_to_string(&codex).unwrap(), toml);
    f.run(&["rollback"], 0);
    assert_eq!(fs::read_to_string(&codex).unwrap(), original);
    assert!(f.document()["mcpServers"]["github"].is_object());
    f.run(&["rollback"], 0);
    assert_eq!(f.document()["mcpServers"], json!({}));
}

#[test]
fn saved_claude_rename_and_codex_exclusion_leave_one_antigravity_collision() {
    let f = all_harnesses();
    let codex = f.home.path().join("custom/config.toml");
    let agy = f.home.path().join(".gemini/config/mcp_config.json");
    let external = json!({"mcpServers":{"GitHub":{"command":"external"}}});
    f.seed(&external);
    configure(&f, "command='github'\nexclude=['codex','antigravity']");
    f.run(&["sync", "--collision", "github=rename:alternate"], 0);
    let claude = fs::read(&f.target).unwrap();
    fs::create_dir_all(codex.parent().unwrap()).unwrap();
    let original = "[mcp_servers.github]\ncommand='external' # keep\n";
    fs::write(&codex, original).unwrap();
    configure(&f, "command='github'\nexclude=['antigravity']");
    f.run(&["sync", "--collision", "github=exclude"], 0);
    fs::create_dir_all(agy.parent().unwrap()).unwrap();
    fs::write(&agy, external.to_string()).unwrap();
    configure(&f, "command='github'");
    let preview = f.run(&["sync", "--dry-run"], 2);
    assert!(preview.contains("antigravity: FIRST_SYNC_COLLISION GitHub (source github)"));
    f.run(&["sync", "--collision", "GITHUB=takeover"], 0);
    f.run(&["status"], 0);
    assert_eq!(fs::read(&f.target).unwrap(), claude);
    assert_eq!(fs::read_to_string(&codex).unwrap(), original);
    let root: Value = serde_json::from_str(&fs::read_to_string(&agy).unwrap()).unwrap();
    assert_eq!(root["mcpServers"]["GitHub"]["command"], "github");
}

#[test]
fn reserved_json_markers_are_checked_in_both_harnesses() {
    for agy in [false, true] {
        let f = all_harnesses();
        let target = if agy {
            f.home.path().join(".gemini/config/mcp_config.json")
        } else {
            f.target.clone()
        };
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        configure(&f, "command='github'");
        for marker in ["Number", "RawValue"] {
            let raw = format!(
                r#"{{"mcpServers":{{"linear":{{"\u0024serde_json::private::{marker}":"123"}}}}}}"#
            );
            fs::write(&target, &raw).unwrap();
            assert!(f.run(&["sync"], 1).contains("UnsupportedTargetShape"));
            assert_eq!(fs::read_to_string(&target).unwrap(), raw);
            assert!(!f.paths.data_dir().join("backups").exists());
        }
    }
}

#[test]
fn runtime_overlays_survive_independent_rollbacks_and_http_skips() {
    use hub_adapters::{CodexAdapter, HarnessAdapter};
    let f = all_harnesses();
    configure(&f, "command='fixture'\nsecret_env={KEY='env://EXAMPLE_ONE'}\n[servers.github.harnesses.codex]\nsecret_env={KEY='env://EXAMPLE_TWO'}\n[servers.remote]\nurl='https://example.invalid/mcp'\nsecret_headers={Authorization='env://EXAMPLE_HEADER'}");
    assert!(f.run(&["sync"], 0).contains("SKIPPED_NO_HEADERS_HELPER"));
    f.run(&["sync", "--dry-run"], 0);
    let codex = fs::read(f.home.path().join("custom/config.toml")).unwrap();
    let entries = CodexAdapter.read_entries(Some(&codex)).unwrap();
    assert_eq!(entries["github"]["env_vars"], json!(["EXAMPLE_TWO"]));
    assert_eq!(
        entries["github"]["args"],
        json!([
            "run-mcp",
            "github",
            "--data-dir",
            f.paths.data_dir(),
            "--harness",
            "codex"
        ])
    );
    assert_eq!(
        entries["remote"]["http_headers_helper_env_vars"],
        json!(["EXAMPLE_HEADER"])
    );
    assert!(entries["remote"]["http_headers_helper"]
        .as_str()
        .unwrap()
        .contains("mcp-headers"));
    assert!(f.document()["mcpServers"]["remote"]["headersHelper"]
        .as_str()
        .unwrap()
        .contains("mcp-headers"));
    let runtime = || {
        serde_json::from_slice::<Value>(
            &fs::read(f.paths.data_dir().join("applied-mcp.json")).unwrap(),
        )
        .unwrap()
    };
    let first = runtime();
    assert_eq!(
        first["harnesses"]["codex"]["github"]["secret_env"]["KEY"],
        "env://EXAMPLE_TWO"
    );
    assert_eq!(
        first["harnesses"]["claude"]["github"]["secret_env"]["KEY"],
        "env://EXAMPLE_ONE"
    );
    assert_eq!(
        first["servers"]["remote"]["secret_headers"]["Authorization"],
        "env://EXAMPLE_HEADER"
    );
    assert!(first["harnesses"]["antigravity"].get("remote").is_none());
    assert!(first["servers"].get("github").is_none());
    let transactions = ledger(&f);
    let tx = transactions["active"][1].as_str().unwrap();
    f.run(&["rollback", "--tx", tx], 0);
    let after = runtime();
    assert_eq!(after["harnesses"]["codex"], json!({}));
    assert_eq!(
        after["servers"]["github"]["secret_env"]["KEY"],
        "env://EXAMPLE_ONE"
    );
    for name in ["claude", "antigravity"] {
        assert_eq!(after["harnesses"][name], first["harnesses"][name]);
    }
}
