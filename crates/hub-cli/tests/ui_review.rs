//! Black-box regressions for the dashboard. Never start a graphical handler.
#![cfg(not(feature = "headless-no-ui"))]
use hub_core::{HostEnv, HostPaths};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Home {
    paths: HostPaths,
    run: PathBuf,
    root: tempfile::TempDir,
}
impl Home {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let paths =
            HostPaths::with_data_dir(&HostEnv::isolated(root.path()), &root.path().join("data"))
                .unwrap();
        paths.create_config_dir().unwrap();
        paths.open_ui_lock().unwrap();
        let run = paths.data_dir().join("run");
        Self { paths, run, root }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_agenthub"));
        let home = self.root.path();
        cmd.env("HOME", home)
            .env("USERPROFILE", home)
            .env("APPDATA", home.join("AppData/Roaming"))
            .env("LOCALAPPDATA", home.join("AppData/Local"))
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("CODEX_HOME")
            .arg("--data-dir")
            .arg(self.paths.data_dir())
            .stdout(Stdio::piped());
        cmd
    }

    fn cli(&self) -> Command {
        let mut cmd = self.command();
        cmd.args(["ui", "--no-open"]);
        cmd
    }

    fn run(&self, args: &[&str]) {
        // Wait for the writer to release the store before any HTTP inspection.
        assert!(self.command().args(args).output().unwrap().status.success());
    }

    fn start(&self) -> Server {
        let mut server = Server {
            child: self.cli().args(["--idle-timeout", "2s"]).spawn().unwrap(),
            host: String::new(),
            code: String::new(),
        };
        let mut lines = BufReader::new(server.child.stdout.take().unwrap()).lines();
        let url = lines.next().unwrap().unwrap();
        server.host = url
            .strip_prefix("http://")
            .unwrap()
            .trim_end_matches('/')
            .to_owned();
        server.code = lines
            .next()
            .unwrap()
            .unwrap()
            .split_whitespace()
            .last()
            .unwrap()
            .to_owned();
        server
    }
    fn config(&self, hub: &str, mcp: &str) {
        for (file, body) in [("hub.toml", hub), ("mcp.toml", mcp)] {
            fs::write(
                self.paths.config_dir().join(file),
                format!("schema_version=1\n{body}"),
            )
            .unwrap();
        }
    }
}
struct Server {
    child: Child,
    host: String,
    code: String,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn send(&self, request: String) -> String {
        let mut socket = TcpStream::connect(&self.host).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(socket, "{request}\r\nConnection: close\r\n\r\n").unwrap();
        let mut bytes = String::new();
        socket.read_to_string(&mut bytes).unwrap();
        bytes
    }
    fn overview(&self) -> serde_json::Value {
        self.read("overview")
    }
    fn read(&self, route: &str) -> serde_json::Value {
        let host = &self.host;
        let mut socket = TcpStream::connect(host).unwrap();
        let body = serde_json::json!({"nonce":self.code}).to_string();
        write!(socket,"POST /api/v1/auth/exchange HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nX-AgentHub-CSRF: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        let json = |response: &str| {
            serde_json::from_str::<serde_json::Value>(response.split_once("\r\n\r\n").unwrap().1)
                .unwrap()
        };
        let auth = json(&response);
        let token = auth["session_token"].as_str().unwrap();
        json(&self.send(format!(
            "GET /api/v1/{route} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}"
        )))
    }
}

#[test]
fn block_001_literal_host_for_static_and_api() {
    let home = Home::new();
    let server = home.start();
    let port = server.host.split_once(':').unwrap().1;
    let mut rejected = Vec::new();
    for path in ["/", "/assets/example.css", "/api/v1/overview"] {
        for bad in [
            format!("[::1]:{port}"),
            format!("127.0.0.1.:{port}"),
            "127.0.0.1:0".to_owned(),
            format!("{}\r\nHost: {}", server.host, server.host),
        ] {
            let response = server.send(format!("GET {path} HTTP/1.1\r\nHost: {bad}"));
            rejected.push(response.starts_with("HTTP/1.1 421"));
        }
    }
    assert!(rejected.iter().all(|ok| *ok), "{rejected:?}");
}

fn stale(disappear: bool) {
    use hub_core::fs::CasFileWriter;
    use std::{net::TcpListener, thread};
    let home = Home::new();
    let lock = home.paths.open_ui_lock().unwrap();
    lock.try_lock().unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let generation = format!(
        "{:032x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let metadata = serde_json::json!({"port":port,"control":generation,"generation":generation});
    CasFileWriter::update_data(&home.paths, "run/ui.json".as_ref(), |_| {
        Ok(metadata.to_string().into_bytes())
    })
    .unwrap();
    let mut client = home.cli().spawn().unwrap();
    let mut contacted = false;
    let mut owner = Some(lock);
    let start = std::time::Instant::now();
    while client.try_wait().unwrap().is_none() {
        if disappear
            && fs::read_dir(&home.run)
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("ui-request-"))
        {
            drop(owner.take());
        }
        if let Ok((mut peer, _)) = listener.accept() {
            contacted = true;
            if disappear {
                drop(owner.take());
            }
            peer.set_read_timeout(Some(Duration::from_millis(500)))
                .unwrap();
            let mut buf = [0; 4096];
            let _ = peer.read(&mut buf);
            let body = serde_json::json!({"nonce":generation,"id":null}).to_string();
            let _ = write!(
                peer,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
        if start.elapsed() > Duration::from_secs(6) {
            let _ = client.kill();
            panic!("reuse timed out")
        }
        thread::sleep(Duration::from_millis(10));
    }
    let result = client.wait_with_output().unwrap();
    if disappear {
        assert!(owner.is_none());
    }
    assert!(
        !contacted && !result.status.success() && result.stdout.is_empty(),
        "stale listener contacted or launch accepted"
    );
}
#[test]
fn block_002_concurrent_startup_with_stale_record() {
    stale(false)
}
#[test]
fn block_002_disappearing_owner() {
    stale(true)
}

#[cfg(unix)]
#[test]
fn block_003_rejected_publication_keeps_original() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new();
    let path = home.run.join("ui.json");
    fs::write(&path, b"existing").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!home
        .cli()
        .args(["--idle-timeout", "1s"])
        .output()
        .unwrap()
        .status
        .success());
    assert_eq!(fs::read(path).unwrap(), b"existing");
}
#[cfg(unix)]
#[test]
fn block_003_replaced_metadata_survives_exit() {
    let home = Home::new();
    let mut server = home.start();
    let file = home.run.join("ui.json");
    fs::rename(&file, home.run.join("saved")).unwrap();
    fs::write(&file, b"replacement").unwrap();
    assert!(server.child.wait().unwrap().success());
    assert_eq!(fs::read(file).unwrap(), b"replacement");
}
#[cfg(unix)]
#[test]
fn block_003_swapped_runtime_cannot_delete_config() {
    let home = Home::new();
    let mut server = home.start();
    let moved = home.run.with_file_name("moved");
    fs::rename(&home.run, &moved).unwrap();
    let sentinel = home.paths.config_dir().join("ui.json");
    fs::write(&sentinel, b"config").unwrap();
    std::os::unix::fs::symlink(home.paths.config_dir(), &home.run).unwrap();
    assert!(server.child.wait().unwrap().success());
    assert_eq!(fs::read(sentinel).unwrap(), b"config");
    assert!(!moved.join("ui.json").exists());
}

#[test]
fn warn_002_distinct_masked_identities_across_harnesses() {
    let home = Home::new();
    let first = "a".repeat(24);
    let second = "b".repeat(25);
    home.config("enabled_harnesses=['claude','codex']",&format!("[servers.{first}]\ncommand='docs'\n[servers.{second}]\ncommand='issues'\nharnesses=['claude']"));
    let snapshot = home.start().overview();
    for name in [&first, &second] {
        assert!(!snapshot.to_string().contains(name));
    }
    let rows = &snapshot["harnesses"];
    for group in ["servers", "pending"] {
        let entries = rows[0][group].as_array().unwrap();
        assert_eq!(entries.len(), 2);
        assert_ne!(entries[0], entries[1]);
        assert_eq!(rows[1][group][0], entries[0]);
        assert_eq!(rows[1][group].as_array().unwrap().len(), 1);
    }
}
#[test]
fn warn_003_skill_exclusion_and_display_spelling() {
    let home = Home::new();
    let dir = home.paths.config_dir().join("skills/Sql-Review");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("SKILL.md"), "").unwrap();
    home.config(
        "enabled_harnesses=['claude','codex']\n[skills.overrides.sql-review]\nexclude=['codex']",
        "",
    );
    let snapshot = home.start().overview();
    assert_eq!(
        snapshot["harnesses"][0]["skills"],
        serde_json::json!(["Sql-Review"])
    );
    assert_eq!(snapshot["harnesses"][1]["skills"], serde_json::json!([]));
}

fn skill(root: &std::path::Path, name: &str) -> PathBuf {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap();
    let markdown = dir.join("SKILL.md");
    fs::write(
        &markdown,
        format!("---\nname: {name}\ndescription: Example\n---\n"),
    )
    .unwrap();
    markdown
}

#[test]
fn r3_overview_respects_includes_and_only_counts_real_sources() {
    let home = Home::new();
    let kit = home.root.path().join("kit");
    skill(&kit, "Selected");
    skill(&kit, "unrelated");
    home.config("enabled_harnesses=['claude','codex']\n[[skills.external_sources]]\nid='kit'\npath='~/kit'\ninclude=['Selected']\n[skills.overrides.selected]\nharnesses=['claude']\n[skills.overrides.unrelated]\nmanual_only=true", "");
    let snapshot = home.start().overview();
    let rows = &snapshot["harnesses"];
    assert_eq!(rows[0]["skills"], serde_json::json!(["Selected"]));
    assert_eq!(rows[1]["skills"], serde_json::json!([]));
    assert_eq!(rows[0]["pending"].as_array().unwrap().len(), 1);
    home.config("[[skills.external_sources]]\nid='kit'\npath='~/kit'\ninclude=[]\n[skills.overrides.selected]\nhide_from_menu=true", "");
    assert_eq!(
        home.start().overview()["harnesses"][0]["skills"],
        serde_json::json!([])
    );
}

#[test]
fn r3_overview_reports_policy_edits_without_writing_the_skill() {
    let home = Home::new();
    let file = skill(&home.paths.config_dir().join("skills"), "guide");
    home.config("", "");
    home.run(&["sync"]);
    let before = fs::read(&file).unwrap();
    assert_eq!(
        home.start().overview()["harnesses"][0]["pending"],
        serde_json::json!([])
    );
    home.config(
        "[skills.overrides.guide]\nmanual_only=true\nhide_from_menu=true",
        "",
    );
    let row = &home.start().overview()["harnesses"][0];
    assert_eq!(row["skills"], serde_json::json!(["guide"]));
    assert_eq!(row["pending"].as_array().unwrap().len(), 1);
    assert_eq!(fs::read(file).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn r3_overview_and_doctor_after_adopt_and_eject() {
    use std::os::unix::fs::symlink;
    let home = Home::new();
    let root = home.root.path().canonicalize().unwrap();
    let links = root.join(".claude/skills");
    fs::create_dir_all(&links).unwrap();
    let kit = root.join("kit");
    skill(&kit, "selected");
    fs::create_dir_all(kit.join("unrelated")).unwrap();
    symlink(root.join("missing"), kit.join("unrelated/broken")).unwrap();
    symlink(kit.join("selected"), links.join("selected")).unwrap();
    symlink(root.join("missing"), links.join("broken")).unwrap();
    home.config("enabled_harnesses=['claude']", "");
    fs::write(
        root.join(".claude.json"),
        r#"{"mcpServers":{"docs":{"command":"fixture"}}}"#,
    )
    .unwrap();
    home.run(&["adopt"]);
    let adopted = home.start().overview();
    assert_eq!(
        adopted["harnesses"][0]["servers"],
        serde_json::json!(["docs"])
    );
    assert_eq!(
        adopted["harnesses"][0]["skills"],
        serde_json::json!(["selected"])
    );
    home.run(&["eject", "--all", "--copy-skills"]);
    let state = home.paths.data_dir().join("state.json");
    let before = fs::read(&state).unwrap();
    let after = home.start().overview();
    assert_eq!(
        after["harnesses"][0]["skills"],
        serde_json::json!(["selected"])
    );
    assert_eq!(after["harnesses"][0]["servers"], serde_json::json!([]));
    let doctor = home.start().read("doctor");
    let issues = doctor["diagnostics"].as_array().unwrap();
    assert_eq!(
        issues
            .iter()
            .filter(|d| d["code"] == "skill_dangling")
            .count(),
        1
    );
    assert!(!issues
        .iter()
        .any(|d| d["code"].as_str().unwrap().contains("journal")));
    assert_eq!(fs::read(state).unwrap(), before);
}

#[test]
fn r3_exclusion_agrees_with_status_after_case_folding() {
    let home = Home::new();
    skill(&home.paths.config_dir().join("skills"), "Sql-Review");
    home.config("enabled_harnesses=['claude','codex']\n[skills.overrides.sql-review]\nharnesses=['claude','codex']\nexclude=['codex']", "");
    let status = home.command().args(["status", "--json"]).output().unwrap();
    assert_eq!(status.status.code(), Some(2));
    let report: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    let diff = report["skills"]["diff"].as_array().unwrap();
    assert!(diff.iter().any(|line| line == "+ claude skill Sql-Review"));
    assert!(!diff.iter().any(|line| line == "+ codex skill Sql-Review"));
    let snapshot = home.start().overview();
    assert_eq!(
        snapshot["harnesses"][0]["skills"],
        serde_json::json!(["Sql-Review"])
    );
    assert_eq!(snapshot["harnesses"][1]["skills"], serde_json::json!([]));
}

#[cfg(unix)]
#[test]
fn r3_dangling_managed_link_is_not_in_sync() {
    let home = Home::new();
    skill(&home.paths.config_dir().join("skills"), "guide");
    home.config("", "");
    home.run(&["sync"]);
    let link = home.root.path().join(".claude/skills/guide");
    fs::remove_file(&link).unwrap();
    let missing = home.root.path().join("missing");
    std::os::unix::fs::symlink(&missing, &link).unwrap();
    let overview = home.start().overview();
    assert_eq!(
        overview["harnesses"][0]["pending"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let doctor = home.start().read("doctor");
    assert!(doctor["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["code"] == "skill_dangling"));
    assert_eq!(fs::read_link(link).unwrap(), missing);
}
