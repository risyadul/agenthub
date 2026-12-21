use super::*;

fn enable(f: &Fixture, ids: &str) {
    fs::write(
        f.paths.config_dir().join("hub.toml"),
        format!("schema_version=1\nenabled_harnesses=[{ids}]\n"),
    )
    .unwrap();
}

fn no_transaction(f: &Fixture) {
    assert!(!f.paths.data_dir().join("state.json").exists());
    assert!(!f.paths.data_dir().join("backups").exists());
}

const TEMPLATE: &str = "https://example.invalid/<tenant>/mcp?token=SYNTHETIC_EXAMPLE";

#[test]
fn desired_template_url_is_wholly_masked_and_never_admitted() {
    let f = fixture();
    configure(&f, &format!("[servers.linear]\nurl='{TEMPLATE}'"));
    // Fixture::run checks both streams for the synthetic canary.
    for (args, code) in [
        (&["status", "--json"][..], 2),
        (&["sync", "--dry-run"][..], 2),
        (&["sync"][..], 1),
    ] {
        let output = f.run(args, code);
        assert!(output.contains("<REDACTED>"));
        assert!(!output.contains("example.invalid"));
        assert!(!f.target.exists());
        no_transaction(&f);
    }
    fs::create_dir_all(f.target.parent().unwrap()).unwrap();
    let before = json!({"mcpServers":{"linear":{"command":"linear"}}});
    f.seed(&before);
    f.run(&["sync", "--collision", "linear=takeover"], 1);
    assert_eq!(f.document(), before);
    no_transaction(&f);
}

#[test]
fn unmanaged_template_url_cannot_escape_preview_or_takeover() {
    let f = fixture();
    fs::create_dir_all(f.target.parent().unwrap()).unwrap();
    f.seed(&json!({"mcpServers":{"linear":{"serverUrl":TEMPLATE}}}));
    let before = fs::read(&f.target).unwrap();
    configure(&f, "[servers.linear]\ncommand='linear'");
    let status: Value = serde_json::from_str(&f.run(&["status", "--json"], 2)).unwrap();
    assert_eq!(
        status["preview"]["mcpServers"]["linear"]["serverUrl"],
        "<REDACTED>"
    );
    f.run(&["sync", "--dry-run"], 2);
    f.run(&["sync"], 2);
    f.run(&["sync", "--dry-run", "--collision", "linear=takeover"], 2);
    f.run(&["sync", "--collision", "linear=takeover"], 1);
    assert_eq!(fs::read(&f.target).unwrap(), before);
    assert_eq!(fs::read_dir(f.target.parent().unwrap()).unwrap().count(), 1);
    no_transaction(&f);
}

fn json_fixture(claude: bool) -> Fixture {
    let mut f = fixture();
    if claude {
        enable(&f, "'claude'");
        f.target = f.home.path().join(".claude.json");
    }
    fs::create_dir_all(f.target.parent().unwrap()).unwrap();
    configure(&f, "[servers.github]\ncommand='github'");
    f
}

#[test]
fn unmanaged_numeric_tokens_survive_sync_and_rollback() {
    for claude in [false, true] {
        let f = json_fixture(claude);
        let values = "18446744073709551617,1.2300000000000000000000000000001,-0,2.50E07";
        let raw = format!(r#"{{"mcpServers":{{"linear":{{"meta":[{values}]}}}}}}"#);
        fs::write(&f.target, raw).unwrap();
        for command in ["sync", "rollback"] {
            f.run(&[command], 0);
            let text = fs::read_to_string(&f.target).unwrap();
            let _: Value = serde_json::from_str(&text).unwrap();
            let compact = text.split_whitespace().collect::<String>();
            assert!(
                compact.contains(values),
                "{command} changed unmanaged tokens: {compact}"
            );
        }
    }
}

#[test]
fn rejects_duplicate_members_at_every_depth_before_writing() {
    for claude in [false, true] {
        let f = json_fixture(claude);
        for raw in [
            r#"{"mcpServers":{"sentry":{}},"mcpServers":{"linear":{}}}"#,
            r#"{"mcpServers":{"linear":{},"\u006cinear":{}}}"#,
            r#"{"mcpServers":{"linear":{"meta":[{"id":1,"id":2}]}}}"#,
        ] {
            fs::write(&f.target, raw).unwrap();
            for args in [&["status", "--json"][..], &["sync", "--dry-run"], &["sync"]] {
                assert!(f.run(args, 1).contains("UnsupportedTargetShape"));
            }
            assert_eq!(fs::read_to_string(&f.target).unwrap(), raw);
            no_transaction(&f);
        }
    }
}

#[test]
fn only_the_colliding_harness_gets_the_choice() {
    for choice in ["exclude", "rename:alternate"] {
        let f = fixture();
        configure(&f, "[servers.github]\ncommand='github'");
        enable(&f, "'claude'");
        f.run(&["sync"], 0);
        let claude = f.home.path().join(".claude.json");
        let before = fs::read(&claude).unwrap();
        enable(&f, "'claude','antigravity'");
        fs::create_dir_all(f.target.parent().unwrap()).unwrap();
        f.seed(&json!({"mcpServers":{"GitHub":{"command":"external"}}}));
        f.run(&["sync", "--collision", &format!("GITHUB={choice}")], 0);
        assert_eq!(fs::read(&claude).unwrap(), before);
        let servers = &f.document()["mcpServers"];
        assert_eq!(servers["GitHub"]["command"], "external");
        assert_eq!(
            servers.get("alternate").is_some(),
            choice.starts_with("rename")
        );
        f.run(&["status"], 0);
        f.run(&["sync", "--collision", "github=takeover"], 1);
        assert_eq!(fs::read(&claude).unwrap(), before);
    }
}

#[test]
fn ambiguous_takeover_reports_both_harnesses_and_writes_nothing() {
    let f = fixture();
    configure(&f, "[servers.github]\ncommand='github'");
    enable(&f, "'claude','antigravity'");
    fs::create_dir_all(f.target.parent().unwrap()).unwrap();
    let claude = f.home.path().join(".claude.json");
    let raw = r#"{"mcpServers":{"GitHub":{"command":"external"}}}"#;
    fs::write(&f.target, raw).unwrap();
    fs::write(&claude, raw).unwrap();
    for (args, code) in [
        (&["sync", "--collision", "github=takeover"][..], 1),
        (&["sync"][..], 2),
    ] {
        let output = f.run(args, code);
        for harness in ["claude", "antigravity"] {
            assert!(
                output
                    .lines()
                    .any(|line| line.contains("FIRST_SYNC_COLLISION")
                        && line.contains(harness)
                        && line.contains("github")),
                "{output}"
            );
        }
        for path in [&claude, &f.target] {
            assert_eq!(fs::read_to_string(path).unwrap(), raw);
        }
        no_transaction(&f);
    }
}

#[cfg(unix)]
#[test]
fn disabled_claude_ownership_cannot_be_reused_through_an_alias() {
    let f = fixture();
    configure(
        &f,
        "[servers.github]\ncommand='github'\nharnesses=['claude']",
    );
    enable(&f, "'claude'");
    f.run(&["sync"], 0);
    let claude = f.home.path().join(".claude.json");
    let state = f.paths.data_dir().join("state.json");
    let before = fs::read(&claude).unwrap();
    let ledger = fs::read(&state).unwrap();
    fs::create_dir_all(f.target.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&claude, &f.target).unwrap();
    enable(&f, "'antigravity'");
    for args in [&["sync"][..], &["status", "--json"], &["sync", "--dry-run"]] {
        f.run(args, 1);
        assert!(f.target.is_symlink());
        assert_eq!(fs::read(&claude).unwrap(), before);
        assert_eq!(fs::read(&state).unwrap(), ledger);
        assert_eq!(
            fs::read_dir(f.paths.data_dir().join("backups"))
                .unwrap()
                .count(),
            1
        );
    }
}

#[cfg(unix)]
#[test]
fn first_sync_under_group_writable_umask_creates_private_parents() {
    use std::os::unix::fs::PermissionsExt;
    for existing in [false, true] {
        let f = fixture();
        configure(&f, "[servers.github]\ncommand='github'");
        let home = f.home.path();
        let gemini = home.join(".gemini");
        if existing {
            fs::create_dir(&gemini).unwrap();
            fs::set_permissions(&gemini, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let output = Command::new("/bin/sh")
            .env_clear()
            .env("HOME", home)
            .env("PATH", home.join("bin"))
            .current_dir(home)
            .args([
                "-c",
                r#"umask 0002; exec "$1" sync"#,
                "sh",
                env!("CARGO_BIN_EXE_agenthub"),
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let mode = |p: &std::path::Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&gemini), if existing { 0o755 } else { 0o700 });
        assert_eq!(mode(&gemini.join("config")), 0o700);
        strict(&f);
    }
}

#[test]
fn comment_only_drift_is_previewed_and_rewritten_once() {
    let f = fixture();
    configure(&f, "[servers.github]\ncommand='github'");
    f.run(&["sync"], 0);
    let state = f.paths.data_dir().join("state.json");
    let ledger = fs::read(&state).unwrap();
    let original = strict(&f);
    let raw = format!("// legacy\n{original:#}\n/* trailing comment */\n");
    fs::write(&f.target, &raw).unwrap();
    for args in [&["status", "--json"][..], &["sync", "--dry-run"]] {
        let output = f.run(args, 2);
        assert_eq!(output.matches("Legacy JSONC").count(), 1);
        if args[0] == "status" {
            let report: Value = serde_json::from_str(&output).unwrap();
            assert_eq!(report["rewrite_required"], true);
            assert_eq!(report["clean"], false);
        }
        assert_eq!(fs::read_to_string(&f.target).unwrap(), raw);
        assert_eq!(fs::read(&state).unwrap(), ledger);
    }
    let output = f.run(&["sync"], 0);
    assert!(!output.contains("Already in sync"));
    assert_eq!(strict(&f), original);
    assert_eq!(fs::read(&state).unwrap(), ledger);
    let again = f.run(&["sync"], 0);
    assert!(!again.contains("Legacy JSONC") && again.contains("Already in sync"));
    assert_eq!(fs::read(&state).unwrap(), ledger);
    f.run(&["status"], 0);
    f.run(&["rollback"], 0);
    assert_eq!(strict(&f)["mcpServers"], json!({}));
}

#[cfg(unix)]
#[test]
fn persisted_harness_binding_survives_removing_the_original_link() {
    use std::os::unix::fs::symlink;
    let f = fixture();
    let shared = f.home.path().join("fixture.json");
    let claude = f.home.path().join(".claude.json");
    fs::write(&shared, "{}").unwrap();
    symlink(&shared, &claude).unwrap();
    enable(&f, "'claude'");
    configure(
        &f,
        "[servers.github]\ncommand='github'\nharnesses=['claude']",
    );
    f.run(&["sync"], 0);
    fs::remove_file(claude).unwrap();
    fs::create_dir_all(f.target.parent().unwrap()).unwrap();
    symlink(&shared, &f.target).unwrap();
    enable(&f, "'antigravity'");
    let before = fs::read(&shared).unwrap();
    let state = f.paths.data_dir().join("state.json");
    let ledger = fs::read(&state).unwrap();
    f.run(&["sync"], 1);
    assert_eq!(fs::read(shared).unwrap(), before);
    assert_eq!(fs::read(state).unwrap(), ledger);
}

#[path = "upgrade.rs"]
mod upgrade;
