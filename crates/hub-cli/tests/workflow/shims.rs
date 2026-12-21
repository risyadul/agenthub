use super::*;
use hub_adapters::{CodexAdapter, HarnessAdapter};
use hub_secrets::{FileSecretStore, SecretStore, SecretValue};
use std::path::Path;

fn write(file: PathBuf, content: &str) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, content).unwrap();
}

#[test]
fn wrapped_stdio_covered_by_enabled_claude_plugin_is_excluded_by_default() {
    let f = Fixture::new();
    f.configure(
        "command='npx'\nargs=['-y','@example/tools','serve']\nsecret_env={A='env://DEMO_INPUT'}",
    );
    let claude = f.home.path().join(".claude");
    write(
        claude.join("plugins/cache/local/tools/1/.mcp.json"),
        include_str!("../../../hub-adapters/tests/fixtures/claude/plugin.json"),
    );
    let toggle = |on| {
        write(
            claude.join("settings.json"),
            &json!({"enabledPlugins":{"tools@local":on}}).to_string(),
        )
    };
    toggle(true);
    assert!(f
        .run(&["sync"], 0)
        .contains("claude demo COVERED_BY_PLUGIN"));
    assert!(!f.target.exists());
    toggle(false);
    f.run(&["sync"], 0);
    assert_eq!(
        f.document()["mcpServers"]["demo"]["args"],
        json!([
            "run-mcp",
            "demo",
            "--data-dir",
            f.paths.data_dir(),
            "--harness",
            "claude"
        ])
    );
    toggle(true);
    assert!(f
        .run(&["status", "--json"], 2)
        .contains("COVERED_BY_PLUGIN"));
    f.run(&["sync"], 0);
    assert!(f.document()["mcpServers"].get("demo").is_none());
}

#[test]
fn enabled_plugin_coverage_is_local_to_each_harness() {
    check_plugin_coverage(false);
}

#[cfg(unix)]
#[test]
fn linked_codex_config_uses_the_same_plugin_toggles() {
    check_plugin_coverage(true);
}

fn check_plugin_coverage(linked: bool) {
    let f = Fixture::new();
    f.configure(
        "url='https://example.invalid/tools'\n[servers.other]\nurl='https://example.invalid/other'",
    );
    all(&f);
    let root = f.home.path();
    let config = root.join("custom/config.toml");
    write(
        config.clone(),
        "[plugins.\"tools@local\"]\nenabled = true\n",
    );
    #[cfg(unix)]
    if linked {
        let destination = root.join("settings.toml");
        fs::rename(&config, &destination).unwrap();
        std::os::unix::fs::symlink(destination, &config).unwrap();
    }
    write(
        root.join("custom/plugins/cache/local/tools/1/.mcp.json"),
        include_str!("../../../hub-adapters/tests/fixtures/codex/plugin.json"),
    );
    write(
        root.join(".gemini/config/config.json"),
        r#"{"plugins":{"tools":{"enabled":true}}}"#,
    );
    write(
        root.join(".gemini/config/plugins/tools/mcp_config.json"),
        include_str!("../../../hub-adapters/tests/fixtures/antigravity/plugin.json"),
    );
    assert_eq!(f.run(&["sync"], 0).matches("COVERED_BY_PLUGIN").count(), 2);
    assert!(f.document()["mcpServers"]["demo"].is_object());
    assert_eq!(config.is_symlink(), linked);
    let codex = CodexAdapter
        .read_entries(Some(&fs::read(config).unwrap()))
        .unwrap();
    assert!(!codex.contains_key("demo") && codex.contains_key("other"));
    let agy = agy(&f);
    assert!(agy.get("demo").is_none() && agy["other"].is_object());
}

fn agy(f: &Fixture) -> Value {
    serde_json::from_slice::<Value>(
        &fs::read(f.home.path().join(".gemini/config/mcp_config.json")).unwrap(),
    )
    .unwrap()["mcpServers"]
        .clone()
}

fn all(f: &Fixture) {
    fs::write(
        f.paths.config_dir().join("hub.toml"),
        "schema_version=1\nenabled_harnesses=['claude','codex','antigravity']",
    )
    .unwrap();
}

// A standalone test executable copied into the sandbox. Record a launch
// before inspecting its environment so even partial injection is observable.
#[test]
fn probe() {
    if std::env::var_os("IS_SHIM_PROBE").is_none() {
        return;
    }
    #[cfg(windows)]
    if let Ok(mode) = std::env::var("TEST_ACTION") {
        return review::action(&mode);
    }
    fs::write("launched", "yes").unwrap();
    let values = ["FIRST", "SECOND", "MODE"].map(|name| std::env::var(name).unwrap());
    fs::write("observed", values.join("/")).unwrap();
}

// fs::copy has closed its writer, but a concurrent fork can retain the
// writable descriptor until exec. Only retry a refused launch, never a
// nonzero exit from a command that has already run.
fn launch_copy(
    mut launch: impl FnMut() -> std::io::Result<std::process::Output>,
) -> std::io::Result<std::process::Output> {
    #[cfg(target_os = "linux")]
    for millis in [1, 2, 4, 8, 16, 32, 64, 128] {
        match launch() {
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(millis));
            }
            result => return result,
        }
    }
    launch()
}

#[cfg(target_os = "linux")]
#[test]
fn copied_cli_recovers_after_last_writer_closes() {
    let f = Fixture::new();
    let path = f.home.path().join("agenthub");
    fs::copy(env!("CARGO_BIN_EXE_agenthub"), &path).unwrap();
    let mut writer = Some(fs::OpenOptions::new().write(true).open(&path).unwrap());
    let mut command = Command::new(&path);
    command.arg("--version");
    let output = launch_copy(|| {
        let result = command.output();
        if writer.take().is_some() {
            assert!(result
                .as_ref()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::ExecutableFileBusy));
        }
        result
    })
    .unwrap();
    assert!(output.status.success());
}

fn prepare(f: &Fixture, custom: bool, canary: &str) -> PathBuf {
    let root = f.home.path();
    let data = if custom {
        f.paths.data_dir().parent().unwrap().join("private data")
    } else {
        f.paths.data_dir().to_owned()
    };
    let paths = HostPaths::with_data_dir(&HostEnv::isolated(root), &data).unwrap();
    let exe = if cfg!(windows) {
        "./probe.exe"
    } else {
        "./probe"
    };
    fs::copy(std::env::current_exe().unwrap(), root.join(exe)).unwrap();
    let config = format!(
        r#"command='{exe}'
args=['--exact','shims::probe']
env={{IS_SHIM_PROBE='yes',MODE='initial'}}
secret_env={{FIRST='secret://demo/one',SECOND='env://INPUT'}}
[servers.remote]
url='https://example.invalid/tools'
secret_headers={{First='secret://demo/one',Second='env://INPUT'}}"#
    );
    let dir = data.to_str().unwrap();
    f.run(&["init", "--data-dir", dir], 0);
    fs::write(
        paths.config_dir().join("mcp.toml"),
        format!("schema_version=1\n[servers.demo]\n{config}"),
    )
    .unwrap();
    if custom {
        all(f);
    }
    FileSecretStore::open(&paths)
        .unwrap()
        .set("secret://demo/one", SecretValue::new(canary).unwrap())
        .unwrap();
    if custom {
        // Execute the exact emitted absolute path through a shell, including
        // apostrophes and shell syntax on Unix.
        let bin = root.join(if cfg!(unix) {
            "tool's bin $(false);"
        } else {
            "tool bin"
        });
        fs::create_dir(&bin).unwrap();
        let exe = bin.join(format!("agenthub{}", std::env::consts::EXE_SUFFIX));
        fs::copy(env!("CARGO_BIN_EXE_agenthub"), &exe).unwrap();
        let mut command = Command::new(exe);
        command
            .env_clear()
            .envs(
                f.command(&[])
                    .get_envs()
                    .filter_map(|(key, value)| Some((key, value?))),
            )
            .args(["sync", "--data-dir", dir]);
        let output = launch_copy(|| command.output()).unwrap();
        assert!(output.status.success(), "{output:?}");
    } else {
        f.run(&["sync", "--data-dir", dir], 0);
    }
    data
}

fn stdio(entry: &Value) -> Command {
    let mut command = Command::new(entry["command"].as_str().unwrap());
    command.args(
        entry["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap()),
    );
    command
}

fn shell(line: &str) -> Command {
    #[cfg(unix)]
    {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", line]);
        cmd
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = Command::new("cmd.exe");
        cmd.raw_arg(format!("/d /s /c \"{line}\""));
        cmd
    }
}

#[test]
fn custom_root_beats_decoy_under_changed_and_cleared_home_including_windows_roaming_fallback() {
    let f = Fixture::new();
    let decoy = Fixture::new();
    let data = prepare(&f, true, "orchard");
    prepare(&decoy, false, "meadow");
    let root = f.home.path();
    let claude = f.document()["mcpServers"].clone();
    let codex = CodexAdapter
        .read_entries(Some(&fs::read(root.join("custom/config.toml")).unwrap()))
        .unwrap();
    assert_eq!(codex["demo"]["env_vars"], json!(["INPUT"]));
    assert_eq!(
        codex["remote"]["http_headers_helper_env_vars"],
        json!(["INPUT"])
    );
    let agy = agy(&f);
    assert!(agy.get("remote").is_none());
    for cleared in [false, true] {
        let run = |mut cmd: Command| {
            cmd.current_dir(root).env_clear().env("INPUT", "river");
            if !cleared {
                cmd.envs(
                    decoy
                        .command(&[])
                        .get_envs()
                        .filter_map(|(key, value)| Some((key, value?))),
                );
            }
            let output = cmd.output().unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(output.stderr.is_empty());
            output.stdout
        };
        for entry in [&claude["demo"], &codex["demo"], &agy["demo"]] {
            assert_eq!(entry["args"][3], json!(data));
            run(stdio(entry));
            assert_eq!(
                fs::read_to_string(root.join("observed")).unwrap(),
                "orchard/river/initial"
            );
            fs::remove_file(root.join("observed")).unwrap();
        }
        for line in [
            &claude["remote"]["headersHelper"],
            &codex["remote"]["http_headers_helper"],
        ] {
            let bytes = run(shell(line.as_str().unwrap()));
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap(),
                json!({"First":"orchard","Second":"river"})
            );
        }
    }
}

#[test]
fn unapplied_edit_is_inert_until_sync() {
    let f = Fixture::new();
    prepare(&f, false, "orchard");
    let file = f.paths.config_dir().join("mcp.toml");
    fs::write(
        &file,
        fs::read_to_string(&file)
            .unwrap()
            .replace("initial", "updated"),
    )
    .unwrap();
    for expected in ["initial", "updated"] {
        let result = stdio(&f.document()["mcpServers"]["demo"])
            .current_dir(f.home.path())
            .env_clear()
            .env("INPUT", "river")
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(
            fs::read_to_string(f.home.path().join("observed")).unwrap(),
            format!("orchard/river/{expected}")
        );
        f.run(&["sync"], 0);
    }
}

fn rejected(f: &Fixture, dir: Option<&Path>, input: Option<&str>) {
    for (name, id) in [("run-mcp", "demo"), ("mcp-headers", "remote")] {
        let mut cmd = f.command(&[name, id]);
        if let Some(dir) = dir {
            cmd.arg("--data-dir").arg(dir);
        }
        if let Some(input) = input {
            cmd.env("INPUT", input);
        }
        let out = cmd.output().unwrap();
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "{name} {dir:?} {out:?}"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stderr.contains("orchard") && !stderr.contains("river"));
        assert!(!f.home.path().join("launched").exists());
    }
}

#[test]
fn both_commands_fail_closed_on_bad_roots_missing_env_and_invalid_metadata() {
    let f = Fixture::new();
    let dir = prepare(&f, false, "orchard");
    for invalid in [
        None,
        Some(Path::new("")),
        Some(Path::new("relative")),
        Some(f.paths.config_dir()),
        // PathBuf::join can normalize dot components on verbatim Windows paths.
        Some(Path::new(&format!(
            "{}{}.",
            dir.display(),
            std::path::MAIN_SEPARATOR
        ))),
        Some(&dir.join("absent")),
    ] {
        rejected(&f, invalid, Some("river"));
    }
    assert!(!dir.join("absent").exists());
    for value in [None, Some("")] {
        rejected(&f, Some(&dir), value);
    }
    let file = dir.join("applied-mcp.json");
    let snapshot: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    for field in ["canonical_config_dir", "canonical_data_dir"] {
        for change in [
            None,
            Some(json!("relative")),
            Some(if field == "canonical_config_dir" {
                json!(dir)
            } else {
                json!(f.home.path())
            }),
        ] {
            let mut invalid = snapshot.clone();
            if let Some(change) = change {
                invalid[field] = change;
            } else {
                invalid.as_object_mut().unwrap().shift_remove(field);
            }
            fs::write(&file, invalid.to_string()).unwrap();
            rejected(&f, Some(&dir), Some("river"));
        }
    }
    fs::remove_file(file).unwrap();
    rejected(&f, Some(&dir), Some("river"));
}

#[test]
fn both_commands_refuse_redirected_files_aliases_and_insecure_permissions() {
    #[cfg(unix)]
    use std::os::unix::fs::{symlink as link_file, symlink as link_dir, PermissionsExt};
    #[cfg(windows)]
    use std::os::windows::fs::{symlink_dir as link_dir, symlink_file as link_file};
    let f = Fixture::new();
    let dir = prepare(&f, false, "orchard");
    // Change the current ConfigDir to overlap an otherwise valid, populated
    // root. Recorded metadata alone cannot authorize this launch.
    let config = f.paths.config_dir();
    let saved = config.with_file_name("saved");
    fs::rename(config, &saved).unwrap();
    link_dir(&dir, config).unwrap();
    rejected(&f, Some(&dir), Some("river"));
    #[cfg(unix)]
    fs::remove_file(config).unwrap();
    #[cfg(windows)]
    fs::remove_dir(config).unwrap();
    fs::rename(saved, config).unwrap();
    let alias = f.home.path().join("alias");
    link_dir(&dir, &alias).unwrap();
    rejected(&f, Some(&alias), Some("river"));
    for name in ["applied-mcp.json", "secrets.json"] {
        let file = dir.join(name);
        let other = dir.join("other");
        fs::rename(&file, &other).unwrap();
        link_file(&other, &file).unwrap();
        rejected(&f, Some(&dir), Some("river"));
        fs::remove_file(&file).unwrap();
        fs::write(&file, fs::read(&other).unwrap()).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(assert_private_file(&file).is_err());
        rejected(&f, Some(&dir), Some("river"));
        fs::remove_file(&file).unwrap();
        fs::rename(other, file).unwrap();
    }
}

#[cfg(windows)]
#[test]
fn info_002_no_appdata_uses_roaming_folder_for_both_direct_helpers() {
    let f = Fixture::new();
    let dir = prepare(&f, false, "orchard");
    let dos = dir.to_str().unwrap().strip_prefix(r"\\?\").unwrap();
    for (name, id) in [("run-mcp", "demo"), ("mcp-headers", "remote")] {
        let out = f
            .command(&[name, id, "--data-dir", dos])
            .env_clear()
            .env("INPUT", "river")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        if name == "mcp-headers" {
            assert_eq!(
                serde_json::from_slice::<Value>(&out.stdout).unwrap()["First"],
                "orchard"
            );
        } else {
            assert_eq!(
                fs::read_to_string(f.home.path().join("observed")).unwrap(),
                "orchard/river/initial"
            );
        }
    }
}

#[path = "shims/review.rs"]
mod review;
