use super::*;
#[cfg(unix)]
use std::os::unix::fs::{symlink as link_dir, symlink as link_file};
#[cfg(windows)]
use std::os::windows::fs::{symlink_dir as link_dir, symlink_file as link_file};

fn invoke(f: &Fixture, mut command: Command, expected: Option<&str>, http: bool) {
    let root = f.home.path();
    let output = command
        .current_dir(root)
        .env_clear()
        .env("INPUT", "river")
        .output()
        .unwrap();
    let Some(expected) = expected else {
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "unexpected helper success or output"
        );
        assert!(!root.join("launched").exists());
        return;
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    if http {
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap()["First"],
            expected
        );
    } else {
        assert_eq!(
            fs::read_to_string(root.join("observed")).unwrap(),
            format!("{expected}/river/initial")
        );
        fs::remove_file(root.join("launched")).unwrap();
        fs::remove_file(root.join("observed")).unwrap();
    }
}

fn change(f: &Fixture, route: &str) {
    FileSecretStore::open(&f.paths)
        .unwrap()
        .set("secret://demo/two", SecretValue::new("meadow").unwrap())
        .unwrap();
    let path = f.paths.config_dir().join("mcp.toml");
    let next = fs::read_to_string(&path)
        .unwrap()
        .replace("/tools", route)
        .replace("demo/one", "demo/two");
    fs::write(path, next).unwrap();
    f.run(&["sync"], 0);
}

#[test]
fn block_001_header_binding_across_publication_and_rollback() {
    check_publication("/other");
}

#[test]
fn r2_block_001_slash_only_publication_and_rollback() {
    check_publication("/tools/");
}

fn check_publication(route: &str) {
    let f = Fixture::new();
    let data = prepare(&f, false, "orchard");
    let snapshot = data.join("applied-mcp.json");
    let before = fs::read(&snapshot).unwrap();
    let helper = || {
        f.document()["mcpServers"]["remote"]["headersHelper"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let a = helper();
    change(&f, route);
    let b = helper();
    let after = fs::read(&snapshot).unwrap();
    // Model a landed native patch before the pending snapshot is published.
    fs::write(&snapshot, before).unwrap();
    invoke(&f, shell(&b), None, true);
    invoke(&f, shell(&a), Some("orchard"), true);
    fs::write(&snapshot, after).unwrap();
    invoke(&f, shell(&a), None, true);
    invoke(&f, shell(&b), Some("meadow"), true);
    f.run(&["rollback"], 0);
    assert_eq!(helper(), a);
    invoke(&f, shell(&b), None, true);
    invoke(&f, shell(&a), Some("orchard"), true);
}

#[test]
fn r2_block_001_journal_rejects_slash_only_substitution() {
    use hub_core::{state::Journal, Error};
    let f = Fixture::new();
    let data = prepare(&f, false, "orchard");
    let tx = ledger(&f)["active"][0].as_str().unwrap().to_owned();
    let file = data.join("backups").join(format!("{tx}.journal.json"));
    let mut journal: Journal = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    journal.validate().unwrap();
    let edit = journal.files[0].edits.get_mut("remote").unwrap();
    let entry = edit.new.as_mut().unwrap();
    assert_eq!(entry["url"], "https://example.invalid/tools");
    entry["url"] = "https://example.invalid/tools/".into();
    assert!(matches!(journal.validate(), Err(Error::UnsafeJournal)));
}

#[test]
fn block_002_switch_sole_harness_and_rollback_independently() {
    let f = Fixture::new();
    prepare(&f, false, "orchard");
    let claude = f.document()["mcpServers"].clone();
    let first = |expected| {
        invoke(&f, stdio(&claude["demo"]), expected, false);
        invoke(
            &f,
            shell(claude["remote"]["headersHelper"].as_str().unwrap()),
            expected,
            true,
        );
    };
    first(Some("orchard"));
    write(
        f.paths.config_dir().join("hub.toml"),
        "schema_version=1\nenabled_harnesses=['codex']",
    );
    change(&f, "/other");
    let codex = CodexAdapter
        .read_entries(Some(
            &fs::read(f.home.path().join("custom/config.toml")).unwrap(),
        ))
        .unwrap();
    let second = |expected| {
        invoke(&f, stdio(&codex["demo"]), expected, false);
        invoke(
            &f,
            shell(codex["remote"]["http_headers_helper"].as_str().unwrap()),
            expected,
            true,
        );
    };
    first(Some("orchard"));
    second(Some("meadow"));
    let tx = ledger(&f)["active"][0].as_str().unwrap().to_owned();
    f.run(&["rollback", "--tx", &tx], 0);
    first(None);
    second(Some("meadow"));
    for (name, id, http) in [("run-mcp", "demo", false), ("mcp-headers", "remote", true)] {
        let mut manual = f.command(&[name, id, "--data-dir", f.paths.data_dir().to_str().unwrap()]);
        invoke(&f, manual, Some("meadow"), http);
        manual = f.command(&[
            name,
            id,
            "--data-dir",
            f.paths.data_dir().to_str().unwrap(),
            "--harness",
            "claude",
        ]);
        invoke(&f, manual, None, http);
    }
}

#[test]
fn warn_004_parse_failures_are_sanitized() {
    let f = Fixture::new();
    let data = prepare(&f, false, "orchard");
    for (name, id) in [("run-mcp", "demo"), ("mcp-headers", "remote")] {
        let help = f.command(&[name, "--help"]).output().unwrap();
        assert!(help.status.success() && !help.stdout.is_empty());
        for extra in [&["--harness", "blueberry"][..], &["blueberry"]] {
            let out = f
                .command(&[name, id, "--data-dir", data.to_str().unwrap()])
                .env("INPUT", "river")
                .args(extra)
                .output()
                .unwrap();
            assert!(!out.status.success() && out.stdout.is_empty());
            assert!(!String::from_utf8_lossy(&out.stderr).contains("blueberry"));
            assert!(!f.home.path().join("launched").exists());
        }
    }
}

const PLUGIN: &str = r#"{"mcpServers":{"sample":{"command":"second"}}}"#;
const SETTINGS: &str = r#"{"enabledPlugins":{"tools@demo":true}}"#;
const CACHE: &str = ".claude/plugins/cache/demo/tools";

fn inventory() -> Fixture {
    let f = Fixture::new();
    f.configure("command='first'");
    all(&f);
    f.run(&["sync"], 0);
    f.configure("command='second'");
    write(f.home.path().join(".claude/settings.json"), SETTINGS);
    f
}

fn refuses(f: &Fixture) -> String {
    let root = f.home.path();
    let paths = [
        f.target.clone(),
        root.join("custom/config.toml"),
        root.join(".gemini/config/mcp_config.json"),
        f.paths.data_dir().join("applied-mcp.json"),
        f.paths.data_dir().join("state.json"),
    ];
    let read = || paths.each_ref().map(|p| fs::read(p).unwrap());
    let before = read();
    let output = f.command(&["sync"]).output().unwrap();
    assert!(
        !output.status.success() && output.stdout.is_empty(),
        "invalid plugin inventory accepted"
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains("blueberry"));
    assert!(read() == before);
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn r2_block_004_double_port_cannot_remove_a_managed_endpoint() {
    let f = Fixture::new();
    f.configure("url='https://example.invalid:8443/tools'");
    all(&f);
    f.run(&["sync"], 0);
    assert_eq!(
        f.document()["mcpServers"]["demo"]["url"],
        "https://example.invalid:8443/tools"
    );
    write(f.home.path().join(".claude/settings.json"), SETTINGS);
    write(
        f.home.path().join(CACHE).join(".mcp.json"),
        include_str!("../../../../hub-adapters/tests/fixtures/claude/double-port.json"),
    );
    let diagnostic = refuses(&f);
    assert!(diagnostic.contains("UnsupportedTargetShape"));
    assert!(!diagnostic.contains("example.invalid"));
}

#[test]
fn r2_warn_005_help_explains_windows_native_arguments() {
    let f = Fixture::new();
    let help = f.run(&["run-mcp", "--help"], 0);
    for word in ["Windows", ".cmd", ".bat", "node.exe", "separate argument"] {
        assert!(help.contains(word), "missing help for {word}");
    }
}

#[test]
fn block_003_external_plugin_file() {
    let f = inventory();
    let base = f.home.path().join(CACHE);
    write(
        base.join(".claude-plugin/plugin.json"),
        r#"{"mcpServers":"./sub/servers.json"}"#,
    );
    fs::create_dir_all(base.join("sub")).unwrap();
    let external = f.home.path().join("blueberry");
    write(external.clone(), PLUGIN);
    link_file(external, base.join("sub/servers.json")).unwrap();
    refuses(&f);
}

#[test]
fn block_003_dangling_plugin_file() {
    let f = inventory();
    let base = f.home.path().join(CACHE);
    fs::create_dir_all(&base).unwrap();
    link_file("blueberry", base.join(".mcp.json")).unwrap();
    refuses(&f);
}

#[test]
fn block_003_linked_ancestor() {
    let f = inventory();
    let base = f.home.path().join(CACHE);
    fs::create_dir_all(base.parent().unwrap()).unwrap();
    let external = f.home.path().join("blueberry");
    write(external.join(".mcp.json"), PLUGIN);
    link_dir(external, base).unwrap();
    refuses(&f);
}

#[test]
fn block_003_overlay_redirect() {
    let f = inventory();
    let config = f.home.path().join(".gemini/config");
    write(
        config.join("config.json"),
        r#"{"plugins":{"tools":{"enabled":true}}}"#,
    );
    let overlay = config.join("plugins/tools/com.google.antigravity");
    fs::create_dir_all(&overlay).unwrap();
    let external = f.home.path().join("blueberry");
    write(external.clone(), PLUGIN);
    link_file(external, overlay.join("mcp_config.json")).unwrap();
    refuses(&f);
}

#[test]
fn block_003_current_must_target_a_local_version() {
    let f = inventory();
    let base = f.home.path().join(CACHE);
    fs::create_dir_all(&base).unwrap();
    let other = f.home.path().join("blueberry");
    write(other.join(".mcp.json"), PLUGIN);
    link_dir(other, base.join("current")).unwrap();
    refuses(&f);
}

#[test]
fn block_004_claude_invalid_documents_and_missing_references() {
    let f = inventory();
    let base = f.home.path().join(CACHE);
    let file = base.join(".mcp.json");
    write(
        file.clone(),
        include_str!("../../../../hub-adapters/tests/fixtures/claude/invalid-plugin.json"),
    );
    refuses(&f);
    fs::remove_file(file).unwrap();
    let manifest = base.join(".claude-plugin/plugin.json");
    write(manifest.clone(), r#"{"mcpServers":"blueberry.json"}"#);
    refuses(&f);
    write(manifest, r#"{"mcpServers":"../blueberry.json"}"#);
    refuses(&f);
    write(
        f.home.path().join(".claude/plugins/installed_plugins.json"),
        r#"{"plugins":{"tools@demo":[{"scope":"user","installPath":"blueberry"}]}}"#,
    );
    refuses(&f);
    write(
        f.home.path().join(".claude/settings.json"),
        r#"{"enabledPlugins":["blueberry"]}"#,
    );
    refuses(&f);
}

#[test]
fn block_004_codex_mixed_map_and_invalid_toggle() {
    let f = inventory();
    let base = f.home.path().join("custom");
    write(
        base.join("plugins/cache/demo/tools/1/.mcp.json"),
        include_str!("../../../../hub-adapters/tests/fixtures/codex/invalid-plugin.json"),
    );
    let config = base.join("config.toml");
    let original = fs::read_to_string(&config).unwrap();
    for toggle in ["true", "'blueberry'"] {
        write(
            config.clone(),
            &format!("{original}\n[plugins.'tools@demo']\nenabled={toggle}\n"),
        );
        refuses(&f);
    }
}

#[test]
fn block_004_antigravity_toggle_and_invalid_record() {
    let f = inventory();
    let config = f.home.path().join(".gemini/config");
    write(
        config.join("config.json"),
        include_str!("../../../../hub-adapters/tests/fixtures/antigravity/invalid-plugin.json"),
    );
    refuses(&f);
    write(
        config.join("config.json"),
        r#"{"plugins":{"tools":{"enabled":true}}}"#,
    );
    write(
        config.join("plugins/tools/mcp_config.json"),
        r#"{"mcpServers":{"blueberry":{"command":"second","args":[false]}}}"#,
    );
    refuses(&f);
}

#[test]
fn warn_001_direct_install_ignores_examples() {
    let f = inventory();
    let base = f.home.path().join(CACHE);
    write(
        base.join(".claude-plugin/plugin.json"),
        r#"{"name":"tools"}"#,
    );
    write(base.join("examples/.mcp.json"), PLUGIN);
    f.run(&["sync"], 0);
    assert_eq!(f.document()["mcpServers"]["demo"]["command"], "second");
}

#[test]
fn warn_001_ambiguous_versions_need_authority() {
    let f = inventory();
    let base = f.home.path().join(CACHE);
    write(
        base.join("2/.mcp.json"),
        r#"{"mcpServers":{"sample":{"command":"unrelated"}}}"#,
    );
    write(base.join("1/.mcp.json"), PLUGIN);
    // The inactive directory has a newer mtime, independently of enumeration order.
    #[cfg(unix)]
    fs::File::open(base.join("2"))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(86400))
        .unwrap();
    refuses(&f);
    link_dir("2", base.join("current")).unwrap();
    f.run(&["sync"], 0);
    assert_eq!(f.document()["mcpServers"]["demo"]["command"], "second");
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{
        fs::OpenOptions,
        os::windows::fs::OpenOptionsExt,
        process::Stdio,
        time::{Duration, Instant},
    };

    fn run_probe(f: &Fixture, mode: &str) -> Command {
        let mut cmd = stdio(&f.document()["mcpServers"]["demo"]);
        cmd.current_dir(f.home.path())
            .env_clear()
            .env("INPUT", "river")
            .env("TEST_ACTION", mode)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd
    }

    #[test]
    fn warn_003_native_exit_status() {
        let f = Fixture::new();
        prepare(&f, false, "orchard");
        for code in [7, 3010, 0xc0000005_u32 as i32] {
            let status = run_probe(&f, &code.to_string()).status().unwrap();
            assert_eq!(status.code(), Some(code));
        }
    }

    #[test]
    fn r2_warn_005_batch_only_path_and_explicit_names_are_refused() {
        for extension in ["cmd", "bat"] {
            let f = Fixture::new();
            let wrapper = format!("orchard-run.{extension}");
            write(
                f.home.path().join("bin").join(&wrapper),
                "@echo off\r\necho yes > launched\r\n",
            );
            for name in ["orchard-run", &wrapper] {
                f.configure(&format!(
                    "command='{name}'\nsecret_env={{FIRST='env://INPUT'}}"
                ));
                f.run(&["sync"], 0);
                let result = f
                    .command(&[
                        "run-mcp",
                        "demo",
                        "--data-dir",
                        f.paths.data_dir().to_str().unwrap(),
                    ])
                    .env("INPUT", "river")
                    .output()
                    .unwrap();
                assert!(!result.status.success() && result.stdout.is_empty());
                assert!(!f.home.path().join("launched").exists());
                let diagnostic = String::from_utf8(result.stderr).unwrap();
                assert!(
                    diagnostic.contains("node.exe") && diagnostic.contains("separate argument")
                );
                assert!(!diagnostic.contains("river"));
            }
        }
    }

    #[test]
    fn r2_warn_005_native_path_wins_and_receives_literal_argv() {
        let f = Fixture::new();
        let root = f.home.path();
        write(
            root.join("bin/fruit-run.cmd"),
            "@echo off\r\necho yes > launched\r\n",
        );
        let native = root.join("native tools");
        fs::create_dir(&native).unwrap();
        fs::copy(
            std::env::current_exe().unwrap(),
            native.join("fruit-run.exe"),
        )
        .unwrap();
        let literal = r#"script name & (test) | %INPUT% ! ^ < > "words"\"#;
        f.configure(&format!(
            r#"command='fruit-run'
args=['--exact','shims::probe','--skip','{literal}']
env={{IS_SHIM_PROBE='yes',TEST_ACTION='argv'}}
secret_env={{FIRST='env://INPUT'}}"#
        ));
        f.run(&["sync"], 0);
        let result = stdio(&f.document()["mcpServers"]["demo"])
            .current_dir(root)
            .env_clear()
            .env("INPUT", "river")
            .env(
                "PATH",
                std::env::join_paths([root.join("bin"), native]).unwrap(),
            )
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert!(!root.join("launched").exists());
        let actual: Vec<String> =
            serde_json::from_slice(&fs::read(root.join("arguments")).unwrap()).unwrap();
        assert_eq!(actual, ["--exact", "shims::probe", "--skip", literal]);
    }

    pub(crate) fn action(mode: &str) {
        if mode == "argv" {
            let args = std::env::args().skip(1).collect::<Vec<_>>();
            fs::write("arguments", serde_json::to_vec(&args).unwrap()).unwrap();
            return;
        }
        if let Ok(code) = mode.parse::<i32>() {
            std::process::exit(code);
        }
        // Keep the descriptor open without sharing until the process dies.
        let _held = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(mode)
            .unwrap();
        if mode == "child" {
            let _status = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "shims::probe"])
                .env("TEST_ACTION", "descendant")
                .status()
                .unwrap();
        } else {
            std::thread::sleep(Duration::from_secs(30));
        }
    }

    #[test]
    fn warn_002_supervisor_exit_releases_child_and_descendant_handles() {
        let f = Fixture::new();
        prepare(&f, false, "orchard");
        let mut supervisor = run_probe(&f, "child").spawn().unwrap();
        let files = ["child", "descendant"].map(|name| f.home.path().join(name));
        let start = Instant::now();
        while !files.iter().all(|p| p.exists()) && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let held = files
            .iter()
            .all(|p| p.exists() && fs::File::open(p).is_err());
        supervisor.kill().unwrap();
        supervisor.wait().unwrap();
        assert!(held, "both processes must own a live file handle");
        let start = Instant::now();
        while files.iter().any(|p| fs::File::open(p).is_err()) {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "descendant outlived the job"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
#[cfg(windows)]
pub(super) use windows::action;
