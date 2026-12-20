#![cfg(not(feature = "headless-no-ui"))]
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn request(host: &str, method: &str, path: &str, bearer: &str, body: &str) -> Value {
    let mut socket = TcpStream::connect(host).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(socket, "{method} /api/v1/{path} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nSec-Fetch-Site: same-origin\r\nX-AgentHub-CSRF: 1\r\nContent-Type: application/json\r\nAuthorization: Bearer {bearer}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
    let mut response = String::new();
    socket.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200"));
    assert!(!response.contains("fixture-private-value"));
    assert!(!response.to_lowercase().contains("set-cookie"));
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[test]
fn reuse_and_unmanaged_secrets_never_reach_either_read_endpoint() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let (mut cli, config) = launch(root);
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("hub.toml"),
        "schema_version=1\nenabled_harnesses=['claude','codex','antigravity']",
    )
    .unwrap();
    fs::write(
        config.join("mcp.toml"),
        "schema_version=1\n[servers.docs]\ntransport='http'\nurl='https://example.invalid/mcp'",
    )
    .unwrap();
    let raw = r#"{"mcpServers":{"legacy":{"command":"fixture","env":{"KEY":"fixture-private-value"},"args":["--token","fixture-private-value"]}}}"#;
    fs::write(root.join(".claude.json"), raw).unwrap();
    fs::create_dir_all(root.join(".gemini/config")).unwrap();
    fs::write(root.join(".gemini/config/mcp_config.json"), raw).unwrap();
    fs::create_dir_all(root.join(".codex")).unwrap();
    fs::write(root.join(".codex/config.toml"),"[mcp_servers.legacy]\nurl='https://example.invalid/?key=fixture-private-value'\nhttp_headers={Authorization='fixture-private-value'}").unwrap();
    let mut server = Server(cli.spawn().unwrap());
    let mut lines = BufReader::new(server.0.stdout.take().unwrap()).lines();
    let url = lines.next().unwrap().unwrap();
    let host = url.strip_prefix("http://").unwrap().trim_end_matches('/');
    let first = lines.next().unwrap().unwrap();
    let second = cli.output().unwrap();
    assert!(second.status.success());
    let text = String::from_utf8(second.stdout).unwrap();
    assert_eq!(text.lines().next().unwrap(), url);
    let other = text.lines().nth(1).unwrap();
    assert_ne!(first, other);
    for line in [&first, other] {
        let nonce = line.split_whitespace().last().unwrap();
        let session = request(
            host,
            "POST",
            "auth/exchange",
            "",
            &serde_json::json!({"nonce":nonce}).to_string(),
        );
        let token = session["session_token"].as_str().unwrap();
        let overview = request(host, "GET", "overview", token, "");
        assert_eq!(overview["harnesses"].as_array().unwrap().len(), 3);
        assert_eq!(overview["harnesses"][0]["pending"][0], "docs");
        assert!(request(host, "GET", "doctor", token, "")["clean"].is_boolean());
    }
    assert_eq!(fs::read_to_string(root.join(".claude.json")).unwrap(), raw);
}

fn launch(root: &std::path::Path) -> (Command, std::path::PathBuf) {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_agenthub"));
    for key in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
    ] {
        cli.env(key, root.join(key));
    }
    cli.env("USERPROFILE", root)
        .env("HOME", root)
        .env("CODEX_HOME", root.join(".codex"));
    cli.args([
        "--data-dir",
        root.join("data").to_str().unwrap(),
        "ui",
        "--no-open",
    ])
    .stdout(Stdio::piped());
    let config = root.join(if cfg!(windows) {
        "APPDATA/agenthub/config"
    } else if cfg!(target_os = "macos") {
        ".config/agenthub"
    } else {
        "XDG_CONFIG_HOME/agenthub"
    });

    (cli, config)
}

#[test]
fn first_run_preview_is_read_only_and_confirmation_uses_the_adoption_transaction() {
    let home = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(home.path()).unwrap();
    let (mut cli, config) = launch(&root);
    let mut server = Server(cli.spawn().unwrap());
    let mut lines = BufReader::new(server.0.stdout.take().unwrap()).lines();
    let url = lines.next().unwrap().unwrap();
    let host = url.strip_prefix("http://").unwrap().trim_end_matches('/');
    let first = lines.next().unwrap().unwrap();
    let nonce = first.split_whitespace().last().unwrap();
    let session = request(
        host,
        "POST",
        "auth/exchange",
        "",
        &serde_json::json!({"nonce":nonce}).to_string(),
    );
    let token = session["session_token"].as_str().unwrap();
    let get = |route| request(host, "GET", route, token, "");
    assert_eq!(get("overview")["initialized"], false);
    assert_eq!(get("adopt")["servers"], serde_json::json!({}));
    let data = root.join("data");
    let before = fs::read_dir(&data).unwrap().count();
    fs::write(root.join(".claude.json"),r#"{"mcpServers":{"shared":{"command":"example","env":{"API":"fixture-private-value"}},"inline":{"type":"http","url":"https://example.invalid/?key=fixture-private-value"},"remote":{"type":"http","url":"https://example.invalid/mcp","headers":{"Authorization":"fixture-private-value"}}}}"#).unwrap();
    fs::create_dir_all(root.join(".codex")).unwrap();
    fs::write(
        root.join(".codex/config.toml"),
        "[mcp_servers.shared]\ncommand='example'\n[mcp_servers.node_repl]\ncommand='managed'\n",
    )
    .unwrap();
    for dir in [".agents", ".claude"] {
        let path = root.join(dir).join("skills/demo");
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("SKILL.md"),
            format!("title\n{dir}\nfixture-private-value"),
        )
        .unwrap();
    }
    let skills = root.join(".claude").join("skills");
    for name in ["stale", "unused"] {
        let target = root.join(name);
        let link = skills.join(name);
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        #[cfg(windows)]
        {
            use hub_core::skills::linker::{Link, Tier};
            use std::path::{Component, Prefix};
            fs::create_dir(&target).unwrap();
            fs::write(target.join("SKILL.md"), "temporary").unwrap();
            Link {
                source: target.clone(),
                tier: Tier::Junction,
            }
            .install(&link)
            .unwrap();
            fs::remove_file(target.join("SKILL.md")).unwrap();
            fs::remove_dir(&target).unwrap();
            let raw = fs::read_link(&link).unwrap();
            assert!(matches!(raw.components().next(),
                Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_))));
        }
    }
    let preview = get("adopt");
    assert_eq!(preview["servers"]["shared"].as_array().unwrap().len(), 2);
    assert_eq!(preview["servers"]["shared"][0]["bindings"][0], "API");
    assert_eq!(
        preview["servers"]["remote"][0]["bindings"][0],
        "Authorization"
    );
    assert_eq!(preview["servers"]["inline"][0]["status"], "quarantined");
    assert_eq!(preview["servers"]["node_repl"][0]["status"], "locked");
    assert!(preview["skills"][0]["diffs"][0]
        .as_str()
        .unwrap()
        .contains("@@ -2,1 +2,1 @@"));
    assert_eq!(fs::read_dir(&data).unwrap().count(), before);
    assert!(!config.exists() && !data.join("process.lock").exists());
    assert_eq!(
        preview["dangling"],
        serde_json::json!([["claude", "stale"], ["claude", "unused"]])
    );
    let unrelated = [
        root.join(".claude.json"),
        root.join(".codex/config.toml"),
        root.join(".agents/skills/demo/SKILL.md"),
        skills.join("demo/SKILL.md"),
    ]
    .map(|path| (fs::read(&path).unwrap(), path));
    let cleanup = serde_json::json!({
        "confirmed":true, "preview_id":preview["preview_id"],
        "servers":[], "skills":[], "cleanup":[["claude","unused"]]
    });
    request(host, "POST", "adopt", token, &cleanup.to_string());
    assert_eq!(
        fs::symlink_metadata(skills.join("unused"))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotFound
    );
    assert!(!config.exists() && !data.join("secrets.json").exists());
    for (bytes, path) in unrelated {
        assert!(fs::read(path).unwrap() == bytes);
    }
    let preview = get("adopt");
    assert_eq!(
        preview["dangling"],
        serde_json::json!([["claude", "stale"]])
    );
    let options = serde_json::json!({"confirmed":true,"preview_id":preview["preview_id"],"servers":["shared","remote"],"skills":["demo"],"choices":{"demo":"agents"},"cleanup":preview["dangling"]});
    request(host, "POST", "adopt", token, &options.to_string());
    assert!(fs::read_to_string(config.join("skills/demo/SKILL.md"))
        .unwrap()
        .contains(".agents"));
    assert_eq!(
        fs::symlink_metadata(skills.join("stale"))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotFound
    );
    let secrets = data.join("secrets.json");
    hub_core::permissions::assert_private_file(&secrets).unwrap();
    assert!(fs::read_to_string(secrets)
        .unwrap()
        .contains("fixture-private-value"));
    for file in fs::read_dir(data.join("backups")).unwrap() {
        let path = file.unwrap().path();
        if path.is_file() {
            assert!(!fs::read_to_string(path)
                .unwrap()
                .contains("fixture-private-value"))
        }
    }
    assert!(!fs::read_to_string(config.join("mcp.toml"))
        .unwrap()
        .contains("fixture-private-value"));
    for route in ["overview", "doctor", "adopt", "mcp", "skills"] {
        get(route);
    }
}
