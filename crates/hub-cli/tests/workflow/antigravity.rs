use super::*;

fn fixture() -> Fixture {
    let mut f = Fixture::new();
    f.run(&["init"], 0);
    fs::write(
        f.paths.config_dir().join("hub.toml"),
        "schema_version=1\nenabled_harnesses=['antigravity']",
    )
    .unwrap();
    f.target = f.home.path().join(".gemini/config/mcp_config.json");
    f
}

fn configure(f: &Fixture, servers: &str) {
    fs::write(
        f.paths.config_dir().join("mcp.toml"),
        format!("schema_version=1\n{servers}\n"),
    )
    .unwrap();
}

fn strict(f: &Fixture) -> Value {
    assert_private_file(&f.target).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&f.target).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    serde_json::from_str(&fs::read_to_string(&f.target).unwrap()).unwrap()
}

#[test]
fn strict_migration_preserves_toggles_through_sync_and_inverse() {
    let f = fixture();
    fs::create_dir_all(f.target.parent().unwrap()).unwrap();
    hub_core::fs::CasFileWriter::default()
        .update(&f.target, |_| {
            Ok(br#"{
    // legacy config
    "mcpServers": { /* keep URL */ "sentry":{"serverUrl":"https://example.invalid/a//b"} }
}"#
            .to_vec())
        })
        .unwrap();
    #[cfg(unix)]
    let legacy = {
        let path = f.home.path().join(".gemini/antigravity/mcp_config.json");
        fs::create_dir(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("../config/mcp_config.json", &path).unwrap();
        path
    };
    let first = "[servers.linear]\nurl='https://example.invalid/mcp'\nauth='oauth'";
    configure(&f, first);
    let output = f.run(&["sync"], 0);
    assert_eq!(output.matches("Legacy JSONC").count(), 1);
    assert!(output.contains("Click Restart in the /mcp panel"));
    assert!(!f.home.path().join(".claude.json").exists());
    let mut live = strict(&f);
    assert_eq!(
        live["mcpServers"]["sentry"]["serverUrl"],
        "https://example.invalid/a//b"
    );
    live["mcpServers"]["linear"]["disabled"] = false.into();
    f.seed(&live);
    configure(&f, &format!("{first}\ntimeout_sec=42"));
    assert!(!f.run(&["sync"], 0).contains("Legacy JSONC"));
    live = strict(&f);
    assert_eq!(live["mcpServers"]["linear"]["disabled"], false);
    live["mcpServers"]["linear"]["disabled"] = true.into();
    f.seed(&live);
    for _ in 0..2 {
        assert!(f.run(&["sync"], 0).contains("Already in sync"));
        let status: Value = serde_json::from_str(&f.run(&["status", "--json"], 0)).unwrap();
        assert_eq!(status["drift"], json!({}));
        assert_eq!(strict(&f), live);
    }
    configure(&f, first);
    f.run(&["rollback"], 0);
    live["mcpServers"]["linear"]["timeoutSeconds"] = 180.into();
    assert_eq!(strict(&f), live);
    f.run(&["status"], 0);
    #[cfg(unix)]
    {
        assert!(legacy.is_symlink());
        assert_eq!(
            fs::canonicalize(legacy).unwrap(),
            fs::canonicalize(&f.target).unwrap()
        );
    }
}

#[test]
fn skips_inherited_and_overridden_secret_headers_without_writing_them() {
    let f = fixture();
    configure(
        &f,
        r#"
[servers.github]
url="https://github.example.invalid/mcp"
secret_headers={Authorization="env://SYNTHETIC_HEADER"}
[servers.github.harnesses.antigravity]
name="github"
[servers.linear]
url="https://linear.example.invalid/mcp"
[servers.linear.harnesses.antigravity]
secret_headers={Authorization="secret://linear/SYNTHETIC_KEY"}
[servers.postgres-local]
command="postgres-local"
"#,
    );
    for (args, code) in [
        (&["sync", "--dry-run"][..], 2),
        (&["sync"][..], 0),
        (&["status", "--json"][..], 0),
    ] {
        let output = f.run(args, code);
        assert_eq!(output.matches("SKIPPED_NO_HEADERS_HELPER").count(), 2);
        if code == 2 {
            assert!(!f.target.exists());
        }
    }
    assert_eq!(
        strict(&f),
        json!({"mcpServers":{"postgres-local":{"command":"postgres-local"}}})
    );
    assert_eq!(fs::read_dir(f.target.parent().unwrap()).unwrap().count(), 1);
    for dir in [
        f.paths.data_dir().to_owned(),
        f.paths.data_dir().join("backups"),
    ] {
        for file in fs::read_dir(dir).unwrap() {
            let path = file.unwrap().path();
            if path.is_file() {
                let text = fs::read_to_string(path).unwrap();
                assert!(!text.contains("SYNTHETIC") && !text.contains("Authorization"));
            }
        }
    }
}

#[test]
fn rejects_unknown_shapes_before_any_harness_or_journal_write() {
    let f = fixture();
    fs::write(
        f.paths.config_dir().join("hub.toml"),
        "schema_version=1\nenabled_harnesses=['claude','antigravity']",
    )
    .unwrap();
    configure(&f, "[servers.github]\ncommand='github'");
    fs::create_dir_all(f.target.parent().unwrap()).unwrap();
    for raw in [
        "null",
        "[]",
        r#"{"mcpServers":null}"#,
        r#"{"mcpServers":[]}"#,
        r#"{"mcpServers":{},"future":true}"#,
    ] {
        fs::write(&f.target, raw).unwrap();
        assert!(f.run(&["sync"], 1).contains("UnsupportedTargetShape"));
        assert_eq!(fs::read_to_string(&f.target).unwrap(), raw);
        assert!(!f.paths.data_dir().join("state.json").exists());
        assert!(!f.paths.data_dir().join("backups").exists());
        assert!(!f.home.path().join(".claude.json").exists());
    }
    fs::write(&f.target, "{}").unwrap();
    f.run(&["sync"], 0);
    let report: Value = serde_json::from_str(&f.run(&["status", "--json"], 0)).unwrap();
    assert_eq!(report["harnesses"].as_array().unwrap().len(), 2);
    f.run(&["rollback"], 0);
    assert_eq!(f.document()["mcpServers"], json!({}));
    let claude = f.home.path().join(".claude.json");
    assert!(fs::read_to_string(&claude).unwrap().contains("github"));
    f.run(&["rollback"], 0);
    assert!(!fs::read_to_string(claude).unwrap().contains("github"));
}

#[test]
fn plaintext_and_remote_url_credentials_remain_unsafe() {
    let f = fixture();
    for body in [
        "url='https://example.invalid/?token=SYNTHETIC_QUERY'",
        "url='https://user:SYNTHETIC_PASSWORD@example.invalid'",
        "url='https://example.invalid'\nheaders={Authorization='SYNTHETIC_HEADER'}",
    ] {
        configure(&f, &format!("[servers.linear]\n{body}"));
        assert!(f.run(&["sync"], 1).contains("secret"));
        f.run(&["status", "--json"], 2);
        assert!(!f.target.exists());
        assert!(!f.paths.data_dir().join("backups").exists());
    }
}

#[cfg(unix)]
#[test]
fn refuses_old_agy_and_redirects_into_protected_storage() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let f = fixture();
    configure(&f, "[servers.github]\ncommand='github'");
    let bin = f.home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let agy = bin.join("agy");
    fs::write(
        &agy,
        "#!/bin/sh\necho \"$*\" >> invocation\necho '1.5.31'\n",
    )
    .unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o700)).unwrap();
    let output = f.run(&["sync"], 1);
    assert!(output.contains("agy 1.5.32"));
    assert_eq!(
        fs::read_to_string(f.home.path().join("invocation")).unwrap(),
        "--version\n"
    );
    assert!(!f.target.exists());
    fs::remove_file(agy).unwrap();
    fs::create_dir_all(f.target.parent().unwrap()).unwrap();
    for dir in [f.paths.data_dir(), f.paths.config_dir()] {
        let decoy = dir.join("decoy.json");
        fs::write(&decoy, "{}").unwrap();
        symlink(&decoy, &f.target).unwrap();
        f.run(&["sync"], 1);
        assert_eq!(fs::read_to_string(&decoy).unwrap(), "{}");
        fs::remove_file(&f.target).unwrap();
    }
    assert!(!f.paths.data_dir().join("backups").exists());
}

#[path = "antigravity/review.rs"]
mod review;
