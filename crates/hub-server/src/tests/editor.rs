use super::*;
use hub_core::fs::ProcessLock;

fn session(home: &tempfile::TempDir) -> App {
    let mut app = owner(home);
    app.auth.lock().unwrap().sessions.push("fixture".into());
    app.adopt = |paths, input| {
        // Route fixture with a real selectable discovery and observable apply.
        let mut import = hub_core::adopt::Import::default();
        let candidates =
            std::collections::BTreeMap::from([("demo".to_owned(), json!({"command":"example"}))]);
        import.scan(
            hub_core::state::HarnessId::Claude,
            &candidates,
            &Default::default(),
            |_, _| false,
        );
        if let Some(input) = input {
            // The busy response must come from the route's preflight.
            // A second lock here would hide a missing route guard.
            import.select(&input.servers)?;
            fs::write(paths.data_dir().join("applied"), "done")?;
        }
        Ok(hub_core::adopt::Preview {
            servers: import.discoveries,
            ..Default::default()
        })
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

async fn selection(app: &App) -> Value {
    let plan: Value =
        serde_json::from_str(&check(app, req("GET", "adopt", Value::Null), 200).await).unwrap();
    assert_eq!(plan["servers"]["demo"][0]["status"], "adopt");
    assert!(plan["preview_id"].is_string());
    json!({"confirmed":true,"preview_id":plan["preview_id"],"servers":["demo"],"skills":[]})
}

#[tokio::test]
async fn editor_authorization_and_busy_lock_matrix() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    let confirmed = selection(&app).await;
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
        ("POST", "adopt", confirmed),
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
        let body = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            check(&app, req(method, path, body), 409),
        )
        .await
        .expect("busy request must not queue");
        assert!(body.is_empty());
        if method == "POST" && path == "adopt" {
            // Admission consumed this valid preview before hitting the lock.
            assert!(app.auth.lock().unwrap().previews.is_empty());
            assert!(!app.paths.data_dir().join("applied").exists());
        }
    }
    drop(lock);
    check(&app, req("GET", "secrets", Value::Null), 405).await;
}

#[tokio::test]
async fn r2_block_002_unconfirmed_valid_selection_preserves_preview_and_disk() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    let mut input = selection(&app).await;
    input["confirmed"] = json!(false);
    check(&app, req("POST", "adopt", input.clone()), 400).await;
    assert!(!app.paths.config_dir().exists());
    assert!(!app.paths.data_dir().join("process.lock").exists());
    assert!(!app.paths.data_dir().join("applied").exists());
    input["confirmed"] = json!(true);
    check(&app, req("POST", "adopt", input), 200).await;
    assert!(app.paths.data_dir().join("applied").exists());
}

#[tokio::test]
async fn r2_block_002_unknown_preview_cannot_apply() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    check(
        &app,
        req(
            "POST",
            "adopt",
            json!({"confirmed":true,"preview_id":"unknown","servers":["demo"],"skills":[]}),
        ),
        409,
    )
    .await;
    assert!(!app.paths.data_dir().join("applied").exists());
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
    check(&app, edit_request(&app, "PUT", command("-y")).await, 200).await;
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
    check(&app, edit_request(&app, "PUT", server.clone()).await, 200).await;
    server["url"] = json!("https://example.invalid/?key=fixture-private-value");
    assert!(check(&app, edit_request(&app, "PUT", server).await, 422)
        .await
        .is_empty());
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
    check(
        &app,
        edit_request(&app, "DELETE", json!({"id":"docs"})).await,
        200,
    )
    .await;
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
    check(&app, edit_request(&app, "PUT", stdio.clone()).await, 200).await;
    let result = check(&app, req("GET", "mcp", Value::Null), 200).await;
    assert!(result.contains("env://EXAMPLE_API") && !result.contains("oauth"));
    assert!(!app.paths.data_dir().join("secrets.json").exists());
    for id in ["".into(), "a/b".into(), "a".repeat(65)] {
        stdio["bindings"][0]["key"] = json!(id);
        check(&app, edit_request(&app, "PUT", stdio.clone()).await, 422).await;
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

#[tokio::test]
async fn r1_block_003_refuse_stale_delete_and_put() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    check(&app, req("POST", "mcp", command("-y")), 200).await;
    let revision = current_row(&app).await["revision"].clone();
    let conf = app.paths.config_dir();
    let file = conf.join("mcp.toml");
    let hub = conf.join("hub.toml");
    let initial = fs::read(&hub).unwrap();
    for overlay in [
        "[servers.docs.harnesses.codex]\ncommand='different'",
        "args=['--token','example']",
    ] {
        let text = format!("schema_version=1\n[servers.docs]\ncommand='demo'\n{overlay}\n");
        fs::write(&file, &text).unwrap();
        check(&app, req("PUT", "mcp", command("-y")), 422).await;
        check(&app, req("DELETE", "mcp", json!({"id":"docs"})), 422).await;
        let stale = json!({"id":"docs","revision":revision,"command":"changed"});
        check(&app, req("PUT", "mcp", stale), 409).await;
        assert!(fs::read(&file).unwrap() == text.as_bytes() && fs::read(&hub).unwrap() == initial);
    }
}

#[tokio::test]
async fn r1_block_004_padded_options_do_not_cross_the_wire() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    app.paths.create_config_dir().unwrap();
    for arg in ["--abc2_defghijkl_mnopqs=", "--abc2_defghijkl_mnopqs=="] {
        for route in ["mcp?preview", "mcp"] {
            check(&app, req("POST", route, command(arg)), 422).await;
        }
        let file = app.paths.config_dir().join("mcp.toml");
        fs::write(
            &file,
            format!("schema_version=1\n[servers.docs]\ncommand='demo'\nargs=['{arg}']"),
        )
        .unwrap();
        let result = check(&app, req("GET", "mcp", Value::Null), 200).await;
        assert!(!result.contains(arg));
        fs::remove_file(file).unwrap();
    }
    check(
        &app,
        req("POST", "mcp?preview", command("--max_old_space_size=4096")),
        200,
    )
    .await;
}

#[tokio::test]
async fn r1_block_006_effective_targets_preserve_syntax() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    app.paths.create_config_dir().unwrap();
    let conf = app.paths.config_dir();
    fs::create_dir_all(conf.join("skills/demo")).unwrap();
    fs::write(conf.join("skills/demo/SKILL.md"), "demo").unwrap();
    let rule =
        "harnesses = [\n  'codex', # paused\n  'claude',\n]\nexclude=['antigravity'] # retain\n";
    let hub = format!("schema_version=1\nenabled_harnesses=['claude']\n[skills.demo]\n{rule}");
    fs::write(conf.join("hub.toml"), hub).unwrap();
    let mcp="schema_version=1\n[defaults]\nharnesses=['claude','codex'] # inherited\n[servers.docs]\ntransport='stdio'\ncommand='npx'\nexclude=['antigravity'] # retain\n";
    fs::write(conf.join("mcp.toml"), mcp).unwrap();
    check(
        &app,
        req(
            "PATCH",
            "skills",
            json!({"name":"demo","manual_only":true,"harnesses":["claude"]}),
        ),
        200,
    )
    .await;
    assert!(fs::read_to_string(conf.join("hub.toml"))
        .unwrap()
        .contains(rule));
    let mut edit = command("-y");
    edit["harnesses"] = json!(["claude", "codex"]);
    check(&app, edit_request(&app, "PUT", edit).await, 200).await;
    assert!(fs::read_to_string(conf.join("mcp.toml"))
        .unwrap()
        .starts_with(mcp));
}

#[tokio::test]
async fn r1_block_007_lifecycle_requires_exactly_one_csrf_header() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    for route in ["auth/exchange", "auth/heartbeat", "auth/close"] {
        for duplicate in [true, false] {
            let mut request = req(
                "POST",
                route,
                if route == "auth/exchange" {
                    json!({"nonce":"invalid"})
                } else {
                    json!({"tab_id":"example"})
                },
            );
            if duplicate {
                request
                    .headers_mut()
                    .append("x-agenthub-csrf", "1".parse().unwrap());
            } else {
                request.headers_mut().remove("x-agenthub-csrf");
            }
            check(&app, request, 403).await;
        }
    }
}

#[tokio::test]
async fn r1_warn_001_no_usable_destination() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    let input = json!({"id":"docs","transport":"http","url":"https://example.invalid/api","bindings":[{"key":"Authorization","uri":"secret://docs/API"}],"harnesses":["antigravity"]});
    check(&app, req("POST", "mcp", input), 422).await;
    assert!(!app.paths.config_dir().join("mcp.toml").exists());
}

#[tokio::test]
async fn r1_warn_001_wrapper_only_plugin_coverage() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    let paths = &app.paths;
    let dir = paths.codex_home().unwrap();
    let plugin = dir.join("plugins/cache/local/tools/1");
    fs::create_dir_all(&plugin).unwrap();
    fs::write(
        dir.join("config.toml"),
        "[plugins.\"tools@local\"]\nenabled=true\n",
    )
    .unwrap();
    let wrapper = json!({"command":std::env::current_exe().unwrap(),"args":["run-mcp","docs","--data-dir",paths.data_dir(),"--harness","codex"]});
    fs::write(
        plugin.join(".mcp.json"),
        json!({"mcpServers":{"bundled":wrapper}}).to_string(),
    )
    .unwrap();
    let mut server = command("-y");
    server["harnesses"] = json!(["claude", "codex"]);
    server["bindings"] = json!([{"key":"API","uri":"secret://docs/API"}]);
    let response = check(&app, req("POST", "mcp?preview", server), 200).await;
    assert!(response.contains("COVERED_BY_PLUGIN") && !response.contains("run-mcp"));
}

#[tokio::test]
async fn r1_block_001_direct_secret_creation_cannot_overwrite_a_live_uri() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    let mut body = json!({"id":"docs","key":"API","value":"first"});
    check(&app, req("POST", "secrets", body.clone()), 200).await;
    body["value"] = json!("replacement");
    check(&app, req("POST", "secrets", body), 409).await;
}

#[tokio::test]
async fn r1_block_002_server_rejects_repeated_writes_but_permits_reference_reuse() {
    for http in [true, false] {
        let home = tempfile::tempdir().unwrap();
        let app = session(&home);
        let mut editor = if http {
            json!({"transport":"http","id":"docs","url":"https://example.invalid","harnesses":["claude"]})
        } else {
            command("-y")
        };
        editor["bindings"] = json!([{"key":"First","uri":"secret://docs/API"},{"key":"Second","uri":"secret://docs/API"}]);
        let input = json!({"editor":editor,"create":true,"replacements":[{"key":"First","value":"one"},{"key":"Second","value":"two"}]});
        check(&app, req("POST", "secrets?stage", input), 422).await;
        assert!(!app.paths.data_dir().join("secrets.json").exists());
        check(&app, req("POST", "mcp", editor), 200).await;
    }
}

#[tokio::test]
async fn r1_block_005_one_shot_session_scoped_preview() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    app.auth.lock().unwrap().sessions.push("other".into());
    let preview = || req("GET", "adopt", Value::Null);
    let first: Value = serde_json::from_str(&check(&app, preview(), 200).await).unwrap();
    let next: Value = serde_json::from_str(&check(&app, preview(), 200).await).unwrap();
    assert!(first["preview_id"] != next["preview_id"] && next.get("review").is_none());
    let apply = |plan: &Value| {
        req(
            "POST",
            "adopt",
            json!({"preview_id":plan["preview_id"],"confirmed":true,"servers":["demo"],"skills":[]}),
        )
    };
    check(&app, apply(&first), 409).await;
    let mut other = apply(&next);
    other
        .headers_mut()
        .insert("authorization", "Bearer other".parse().unwrap());
    check(&app, other, 409).await;
    check(&app, apply(&next), 200).await;
    check(&app, apply(&next), 409).await;
}

async fn edit_request(app: &App, method: &str, mut body: Value) -> Request<Body> {
    let row = current_row(app).await;
    if let Some(revision) = row.get("revision") {
        body["revision"] = revision.clone()
    }
    req(method, "mcp", body)
}

async fn current_row(app: &App) -> Value {
    let view: Value =
        serde_json::from_str(&check(app, req("GET", "mcp", Value::Null), 200).await).unwrap();
    view["servers"][0].clone()
}

#[tokio::test]
async fn r2_block_006_stale_url_and_credential_updates_are_rejected() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    let mut first = json!({"id":"docs","transport":"http","url":"https://a.invalid/mcp","bindings":[{"key":"Authorization","uri":"secret://docs/API"}],"harnesses":["claude","codex"]});
    check(&app, req("POST", "mcp", first.clone()), 200).await;
    let initial = current_row(&app).await;
    if let Some(revision) = initial.get("revision") {
        first["revision"] = revision.clone()
    }
    let mut second = first.clone();
    first["harnesses"] = json!(["claude"]);
    first["bindings"][0]["uri"] = json!("secret://docs/NEXT");
    check(&app, req("PUT", "mcp", first), 200).await;
    let path = app.paths.config_dir().join("mcp.toml");
    let before = fs::read(&path).unwrap();
    if let Some(revision) = initial.get("revision") {
        second = json!({"id":"docs","revision":revision});
    }
    second["url"] = json!("https://b.invalid/mcp");
    let stage = json!({"editor":second,"create":false,"replacements":[{"key":"Authorization","value":"example"}]});
    for (method, route, payload) in [
        ("PUT", "mcp?preview", second.clone()),
        ("PUT", "mcp", second),
        ("POST", "secrets?stage", stage),
    ] {
        check(&app, req(method, route, payload), 409).await;
        assert!(fs::read(&path).unwrap() == before);
        assert!(!app.paths.data_dir().join("secrets.json").exists());
    }
    let latest = current_row(&app).await;
    let edit = json!({"id":"docs","revision":latest["revision"],"url":"https://b.invalid/mcp"});
    check(&app, req("PUT", "mcp", edit), 200).await;
    let row = current_row(&app).await;
    assert_eq!(row["harnesses"], json!(["claude"]));
    assert_eq!(
        row["connection"]["bindings"][0]["uri"],
        "secret://docs/NEXT"
    );
    assert_eq!(row["connection"]["url"], "https://b.invalid/mcp");
}

#[tokio::test]
async fn r2_block_004_assignment_boundaries_across_preview_post_and_inventory() {
    for (arg, allowed) in [
        ("--abc2_defghijkl_mnopqs=", false),
        ("--abc2_defghijkl_mnopqs==", false),
        ("--diagnostic_output_directory=-pfixture", false),
        ("--diagnostic_threshold_offset=--token", false),
        (
            "--diagnostic_output_directory=abcd_EFGH_12345678901234",
            false,
        ),
        ("--max_old_space_size=4096", true),
        ("--diagnostic_output_directory=/tmp", true),
        ("--diagnostic_threshold_offset=-1", true),
    ] {
        let home = tempfile::tempdir().unwrap();
        let app = session(&home);
        app.paths.create_config_dir().unwrap();
        for route in ["mcp?preview", "mcp"] {
            check(
                &app,
                req("POST", route, command(arg)),
                if allowed { 200 } else { 422 },
            )
            .await;
        }
        if !allowed {
            fs::write(
                app.paths.config_dir().join("mcp.toml"),
                format!("schema_version=1\n[servers.docs]\ncommand='npx'\nargs=['{arg}']"),
            )
            .unwrap();
        }
        let row = current_row(&app).await;
        assert_eq!(row["editable"], allowed);
        assert_eq!(row.to_string().contains(arg), allowed);
    }
}

const ASSIGNED_CREDENTIALS: [&str; 6] = [
    "--arg=-pfixture",
    "--extra-arg=-pfixture",
    "--arg=-ufixture",
    "--extra-arg=-Hfixture",
    "--arg=PWD=fixture",
    "--extra-arg=--arg=-pfixture",
];

async fn reject_assigned_credentials(route: &str) {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    app.paths.create_config_dir().unwrap();
    let hub = app.paths.config_dir().join("hub.toml");
    let mcp = app.paths.config_dir().join("mcp.toml");
    let original = "schema_version=1\n# unchanged\n";
    fs::write(&hub, original).unwrap();
    fs::write(&mcp, original).unwrap();
    for arg in ASSIGNED_CREDENTIALS {
        let body = check(&app, req("POST", route, command(arg)), 422).await;
        assert!(body.is_empty());
        for file in [&hub, &mcp] {
            assert!(fs::read(file).unwrap() == original.as_bytes());
        }
        assert!(!app.paths.data_dir().join("secrets.json").exists());
    }
}

#[tokio::test]
async fn r3_block_004_preview_rejects_assigned_credentials() {
    reject_assigned_credentials("mcp?preview").await;
}

#[tokio::test]
async fn r3_block_004_post_rejects_assigned_credentials() {
    reject_assigned_credentials("mcp").await;
}

#[tokio::test]
async fn r3_block_004_inventory_withholds_assigned_credentials_and_revision() {
    let home = tempfile::tempdir().unwrap();
    let app = session(&home);
    app.paths.create_config_dir().unwrap();
    let mcp = app.paths.config_dir().join("mcp.toml");
    for arg in ASSIGNED_CREDENTIALS {
        let source = format!("schema_version=1\n[servers.docs]\ncommand='npx'\nargs=['{arg}']\n");
        fs::write(&mcp, &source).unwrap();
        let body = check(&app, req("GET", "mcp", Value::Null), 200).await;
        assert!(!body.contains("fixture"));
        let view: Value = serde_json::from_str(&body).unwrap();
        let row = &view["servers"][0];
        assert_eq!(row["editable"], false);
        assert!(row["connection"].is_null() && row["revision"].is_null());
        assert!(row["effective"]
            .as_array()
            .unwrap()
            .iter()
            .any(|target| { target["state"] == "redacted" && target["connection"].is_null() }));
        assert!(fs::read(&mcp).unwrap() == source.as_bytes());
    }
}
