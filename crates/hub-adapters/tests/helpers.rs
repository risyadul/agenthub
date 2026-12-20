use hub_adapters::{bind_helpers, AntigravityAdapter, ClaudeAdapter, CodexAdapter, ADAPTERS};
use hub_core::{state::safe_entry, HostEnv, HostPaths};
use serde_json::json;

#[test]
fn separate_arguments_and_minimal_allowlists() {
    let temp = tempfile::tempdir().unwrap();
    let paths = HostPaths::with_data_dir(
        &HostEnv::isolated(temp.path()),
        &temp.path().join("runtime data"),
    )
    .unwrap();
    let exe = temp.path().join("program files").join(if cfg!(windows) {
        "agenthub.exe"
    } else {
        "agenthub"
    });
    for &adapter in ADAPTERS {
        let mut entry = json!({"command":"fixture","args":["serve"],"cwd":"project","env":{"MODE":"test"},
            "secret_env":{"A":"env://FROM_HOST","B":"env://FROM_HOST","C":"secret://demo/C"}});
        bind_helpers(adapter, &paths, &exe, "demo", false, &mut entry).unwrap();
        let mut expected =
            json!({"command":exe,"args":["run-mcp","demo","--data-dir",paths.data_dir()]});
        if adapter.id().name() == "codex" {
            expected["env_vars"] = json!(["FROM_HOST"]);
        }
        assert_eq!(entry, expected);
        assert!(safe_entry(&entry));
    }
    let http = json!({"url":"https://example.invalid","secret_headers":{"A":"env://FROM_HOST","B":"secret://demo/B"}});
    let mut entry = http.clone();
    bind_helpers(&CodexAdapter, &paths, &exe, "demo", false, &mut entry).unwrap();
    assert!(safe_entry(&entry));
    assert_eq!(entry["http_headers_helper_env_vars"], json!(["FROM_HOST"]));
    let mut claude = http.clone();
    bind_helpers(&ClaudeAdapter, &paths, &exe, "demo", false, &mut claude).unwrap();
    assert_eq!(claude["headersHelper"], entry["http_headers_helper"]);
    assert!(bind_helpers(
        &AntigravityAdapter,
        &paths,
        &exe,
        "demo",
        false,
        &mut http.clone()
    )
    .is_err());
    assert!(bind_helpers(
        &ClaudeAdapter,
        &paths,
        &exe,
        "demo;echo",
        false,
        &mut http.clone()
    )
    .is_err());
    let unsafe_exe = temp.path().join("bad%name!").join("agenthub.exe");
    #[cfg(windows)]
    assert!(bind_helpers(
        &ClaudeAdapter,
        &paths,
        &unsafe_exe,
        "demo",
        false,
        &mut http.clone()
    )
    .is_err());
    #[cfg(unix)]
    {
        let mut quoted = http;
        let exe = unsafe_exe.join("a'b $(false);").join("agenthub");
        bind_helpers(&ClaudeAdapter, &paths, &exe, "demo", false, &mut quoted).unwrap();
        assert!(safe_entry(&quoted));
        assert!(quoted["headersHelper"].as_str().unwrap().contains("'\\''"));
    }
}
