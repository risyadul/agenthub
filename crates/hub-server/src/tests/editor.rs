use super::*;
use hub_core::fs::ProcessLock;

fn session(home: &tempfile::TempDir) -> App {
    let mut app = owner(home);
    app.auth.lock().unwrap().sessions.push("fixture".into());
    app.adopt = |paths, input| {
        let _guard = if input.is_some() {
            Some(ProcessLock::try_lock(paths)?)
        } else {
            None
        };
        Ok(Default::default())
    };
    app
}

fn req(method: &str, path: &str, data: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(format!("/api/v1/{path}"))
        .header("host", "127.0.0.1:4012")
        .header("origin", "http://127.0.0.1:4012")
        .header("authorization", "Bearer fixture")
        .header("content-type", "application/json")
        .header("x-agenthub-csrf", "1")
        .body(Body::from(data.to_string()))
        .unwrap()
}

fn command(arg: &str) -> Value {
    json!({"id":"docs","command":"npx","args":[arg],"harnesses":["codex"],"transport":"stdio"})
}

#[tokio::test]
async fn editor_authorization_and_busy_lock_matrix() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    let lock = ProcessLock::lock(&app.paths).unwrap();
    for (method, path, body) in [
        ("POST", "sync/preview", json!({})),
        ("POST", "sync/apply", json!({"confirmed":true})),
        ("POST", "sync/rollback", json!({"confirmed":true})),
        ("POST", "eject", json!({"dry_run":true})),
        ("POST", "eject", json!({"dry_run":false,"confirmed":true})),
        ("GET", "mcp", Value::Null),
        ("GET", "skills", Value::Null),
        ("GET", "adopt", Value::Null),
        ("POST", "mcp", command("-y")),
        ("PUT", "mcp", command("-y")),
        ("DELETE", "mcp", json!({"id":"docs"})),
        (
            "POST",
            "secrets",
            json!({"id":"docs","key":"API","value":"fixture-private-value"}),
        ),
        ("DELETE", "secrets", json!({"id":"docs","key":"API"})),
        ("PATCH", "skills", json!({"name":"docs","manual_only":true})),
        ("POST", "adopt", json!({"confirmed":true})),
    ] {
        for (header, status) in [
            ("host", 421),
            ("authorization", 401),
            ("origin", 403),
            ("x-agenthub-csrf", 403),
        ] {
            if method == "GET" && status == 403 {
                continue;
            }
            let mut request = req(method, path, body.clone());
            request.headers_mut().remove(header);
            assert!(check(&app, request, status).await.is_empty());
        }
        let mut malformed = req(method, path, body.clone());
        malformed
            .headers_mut()
            .insert("origin", "https://other.invalid".parse().unwrap());
        check(&app, malformed, 403).await;
        if method != "GET" {
            check(
                &app,
                req(
                    method,
                    path,
                    json!(
                        "x".repeat(if matches!(path, "sync/preview" | "sync/apply") {
                            128 * 1024 + 1
                        } else {
                            4097
                        })
                    ),
                ),
                413,
            )
            .await;
            assert!(check(
                &app,
                req(method, path, json!({"fixture-private-value":true})),
                400
            )
            .await
            .is_empty());
        }
        assert!(check(&app, req(method, path, body), 409).await.is_empty());
    }
    drop(lock);
    check(&app, req("GET", "secrets", Value::Null), 405).await;
    check(&app, req("POST", "adopt", json!({"confirmed":false})), 400).await;
}

#[tokio::test]
async fn warn_004_accepts_underscore_option_assignment() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    check(
        &app,
        req("POST", "mcp", command("--max_old_space_size=4096")),
        200,
    )
    .await;
    let result = check(&app, req("GET", "mcp", Value::Null), 200).await;
    assert!(result.contains("--max_old_space_size=4096"));
}

#[tokio::test]
async fn warn_004_rejects_opaque_padded_and_inline_credentials() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    for arg in [
        "abcd_EFGH_12345678901234",
        "--flag=abcd_EFGH_12345678901234",
        "--some_option=abcd_EFGH_12345678901234",
        "abcd_EFGH_123456789012==",
        "--token=fixture-private-value",
        "--api_key=fixture-private-value",
    ] {
        assert!(check(&app, req("POST", "mcp", command(arg)), 422)
            .await
            .is_empty());
    }
    assert!(!app.paths.config_dir().join("mcp.toml").exists());
}

#[tokio::test]
async fn lossless_updates_and_write_only_credentials() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    let conf = app.paths.config_dir();
    app.paths.create_config_dir().unwrap();
    fs::write(conf.join("hub.toml"),"schema_version=1\nenabled_harnesses=['claude','codex','antigravity']\n[skills.overrides.demo]\nmanual_only   = false # retained\n").unwrap();
    fs::create_dir_all(conf.join("skills/demo")).unwrap();
    fs::write(conf.join("skills/demo/SKILL.md"), "fixture-private-value").unwrap();
    fs::write(conf.join("mcp.toml"),"schema_version=1\n# server\n[servers.docs]\ncommand  = 'fixture' # retained\nargs = [ '-y' ]\n").unwrap();
    check(&app, req("PUT", "mcp", command("-y")), 200).await;
    let text = fs::read_to_string(conf.join("mcp.toml")).unwrap();
    assert!(
        text.contains("# server")
            && text.contains("command  = \"npx\" # retained")
            && text.contains("args = [ '-y' ]")
    );
    check(&app,req("PATCH","skills",json!({"name":"demo","manual_only":true,"hide_from_menu":true,"harnesses":["codex","antigravity"]})),200).await;
    assert!(fs::read_to_string(conf.join("hub.toml"))
        .unwrap()
        .contains("manual_only   = true # retained"));
    let secret = json!({"id":"docs","key":"API","value":"fixture-private-value"});
    let path = app.paths.data_dir().join("secrets.json");
    assert_eq!(
        check(&app, req("POST", "secrets", secret), 200).await,
        "null"
    );
    assert_private_file(&path).unwrap();
    assert!(fs::read_to_string(&path)
        .unwrap()
        .contains("fixture-private-value"));
    let mut server = json!({"id":"docs","transport":"http","harnesses":["claude","antigravity"],"url":"https://example.invalid/mcp","bindings":[{"key":"Authorization","uri":"secret://docs/API"}]});
    check(&app, req("PUT", "mcp", server.clone()), 200).await;
    server["url"] = json!("https://example.invalid/?key=fixture-private-value");
    assert!(check(&app, req("PUT", "mcp", server), 422).await.is_empty());
    for endpoint in ["overview", "mcp", "skills", "doctor", "adopt"] {
        let response = check(&app, req("GET", endpoint, Value::Null), 200).await;
        assert!(!response.contains("fixture-private-value"));
        if endpoint == "mcp" {
            assert!(
                response.contains("SKIPPED_NO_HEADERS_HELPER")
                    && response.contains("secret://docs/API")
            )
        }
        if endpoint == "skills" {
            assert!(
                response.contains("unsupported on Antigravity")
                    && response.contains("unsupported on Codex")
            )
        }
    }
    check(
        &app,
        req("DELETE", "secrets", json!({"id":"docs","key":"API"})),
        200,
    )
    .await;
    assert!(!fs::read_to_string(path)
        .unwrap()
        .contains("fixture-private-value"));
    check(&app, req("DELETE", "mcp", json!({"id":"docs"})), 200).await;
}

#[cfg(unix)]
#[tokio::test]
async fn refuse_linked_editor_destinations() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    app.paths.create_config_dir().unwrap();
    for (folder, file, route, body) in [
        (app.paths.config_dir(), "mcp.toml", "mcp", command("-y")),
        (
            app.paths.data_dir(),
            "secrets.json",
            "secrets",
            json!({"id":"docs","key":"API","value":"fixture-private-value"}),
        ),
    ] {
        let dst = home.path().join("outside");
        let link = folder.join(file);
        std::os::unix::fs::symlink(&dst, &link).unwrap();
        check(&app, req("POST", route, body), 422).await;
        assert!(!dst.exists());
        fs::remove_file(link).unwrap();
    }
}

#[tokio::test]
async fn external_include_filter_and_overrides_never_touch_skill_contents() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    let paths = &app.paths;
    paths.create_config_dir().unwrap();
    for name in ["included", "ignored"] {
        let dir = home.path().join("kit").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), "fixture-private-value").unwrap();
    }
    fs::write(paths.config_dir().join("hub.toml"),"schema_version=1\n[[skills.external_sources]]\nid='kit'\npath='~/kit'\ninclude=['included'] # retain\n").unwrap();
    check(
        &app,
        req(
            "PATCH",
            "skills",
            json!({"name":"included","content":"bad"}),
        ),
        400,
    )
    .await;
    check(
        &app,
        req(
            "PATCH",
            "skills",
            json!({"name":"included","manual_only":true}),
        ),
        200,
    )
    .await;
    let result = check(&app, req("GET", "skills", Value::Null), 200).await;
    assert!(
        !result.contains("ignored")
            && !result.contains("fixture-private-value")
            && result.contains("Read-only mount")
    );
    assert!(fs::read_to_string(paths.config_dir().join("hub.toml"))
        .unwrap()
        .contains("include=['included'] # retain"));
    assert!(
        fs::read_to_string(home.path().join("kit/included/SKILL.md")).unwrap()
            == "fixture-private-value"
    );
}

#[tokio::test]
async fn preview_preserves_files_and_round_trips_oauth_and_environment_names() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    let file = app.paths.config_dir().join("mcp.toml");
    let oauth = json!({"id":"docs","transport":"http","url":"https://example.invalid/api","auth":"oauth","harnesses":["claude","codex","antigravity"]});
    check(&app, req("POST", "mcp?preview", oauth.clone()), 200).await;
    assert!(!file.exists());
    check(&app, req("POST", "mcp", oauth), 200).await;
    assert!(check(&app, req("GET", "mcp", Value::Null), 200)
        .await
        .contains("oauth"));
    let mut stdio = command("-y");
    stdio["bindings"] = json!([{"key":"INPUT","uri":"env://EXAMPLE_API"}]);
    check(&app, req("PUT", "mcp", stdio.clone()), 200).await;
    let result = check(&app, req("GET", "mcp", Value::Null), 200).await;
    assert!(result.contains("env://EXAMPLE_API") && !result.contains("oauth"));
    assert!(!app.paths.data_dir().join("secrets.json").exists());
    for id in ["".into(), "a/b".into(), "a".repeat(65)] {
        stdio["bindings"][0]["key"] = json!(id);
        check(&app, req("PUT", "mcp", stdio.clone()), 422).await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn preview_rejects_insecure_config_before_any_credential_write() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    app.paths.create_config_dir().unwrap();
    fs::set_permissions(app.paths.config_dir(), fs::Permissions::from_mode(0o755)).unwrap();
    check(&app, req("POST", "mcp?preview", command("-y")), 422).await;
    assert!(!app.paths.data_dir().join("process.lock").exists());
}

#[tokio::test]
async fn require_explicit_confirmations_before_dispatch() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    for (path, body) in [
        ("sync/apply", json!({})),
        ("sync/rollback", json!({"confirmed":false})),
        ("eject", json!({"dry_run":false})),
        ("eject", json!({"confirmed":true})),
    ] {
        check(&app, req("POST", path, body), 400).await;
    }
    for path in ["sync/rollback", "eject"] {
        let mut body = json!({"confirmed":true,"confirm_plaintext":true});
        if path == "eject" {
            body["dry_run"] = false.into();
        }
        check(&app, req("POST", path, body.clone()), 400).await;
        body["secrets_policy"] = "materialize-plaintext".into();
        body["confirm_plaintext"] = false.into();
        check(&app, req("POST", path, body.clone()), 400).await;
        body["confirm_plaintext"] = true.into();
        let response = check(&app, req("POST", path, body), 200).await;
        assert!(response.contains("rotate") && response.contains("backups"));
    }
}
