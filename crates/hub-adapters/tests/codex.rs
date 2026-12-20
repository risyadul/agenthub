use hub_adapters::{CodexAdapter, HarnessAdapter, Version, VersionCache, VersionProbe};
use hub_core::{
    config::{Config, Kind},
    planner::Resolution,
    state::Entries,
    Error, HostEnv, HostPaths,
};
use serde_json::json;
use std::{collections::BTreeMap, path::Path};

#[test]
fn native_transports_and_version_floors() {
    let config = Config::parse(
        Kind::Mcp,
        r#"
schema_version=1
[servers.postgres-local]
command="fixture"
args=["--verbose"]
cwd="example"
env={ MODE="test" }
startup_timeout_sec=3.5
tool_timeout_sec=12
[servers.linear]
transport="streamable-http"
auth="oauth"
url="https://example.invalid/mcp"
[servers.linear.harnesses.codex]
timeout_sec=15
"#,
    )
    .unwrap();
    let entries = CodexAdapter.desired(&config).unwrap();
    assert_eq!(
        entries["postgres-local"],
        json!({"command":"fixture","cwd":"example","args":["--verbose"],"env":{"MODE":"test"},"startup_timeout_sec":3.5,"tool_timeout_sec":12})
    );
    assert_eq!(
        entries["linear"],
        json!({"url":"https://example.invalid/mcp","auth":"oauth","startup_timeout_sec":15})
    );
    struct Probe;
    impl VersionProbe for Probe {
        fn probe(&self, _: &Path) -> Result<Version, Error> {
            Ok((0, 142, 0))
        }
    }
    let bin = tempfile::NamedTempFile::new().unwrap();
    let mut version = VersionCache::default().detect(bin.path(), &Probe).unwrap();
    assert!(matches!(
        CodexAdapter.check_version(version, &entries),
        Err(Error::UnsupportedVersion)
    ));
    version.version = (0, 143, 0);
    CodexAdapter.check_version(version, &entries).unwrap();
    for (field, minor) in [
        ("http_headers_helper", 148),
        ("http_headers_helper_env_vars", 174),
    ] {
        let entry = Entries::from([("linear".into(), json!({(field):"example"}))]);
        version.version = (0, minor - 1, 0);
        assert!(CodexAdapter.check_version(version, &entry).is_err());
        version.version = (0, minor, 0);
        CodexAdapter.check_version(version, &entry).unwrap();
    }
}

#[test]
fn rebases_live_toggle_and_tool_policy_without_reformatting() {
    let temp = tempfile::tempdir().unwrap();
    let paths = HostPaths::resolve(&HostEnv::isolated(temp.path())).unwrap();
    let path = CodexAdapter.target_path(&paths).unwrap();
    assert!(path.ends_with(".codex/config.toml"));
    let raw = include_str!("fixtures/codex/config.toml").replace('\n', "\r\n");
    let entries = CodexAdapter.read_entries(Some(raw.as_bytes())).unwrap();
    let plan = CodexAdapter
        .plan(
            path,
            &entries,
            &Default::default(),
            Entries::from([("github".into(), json!({"command":"after","args":["after"]}))]),
            &BTreeMap::from([("github".into(), Resolution::Takeover)]),
        )
        .unwrap();
    let live = raw.replace("false", "true").replace("200", "300");
    let result = CodexAdapter
        .render_patch(Some(live.as_bytes()), &plan.patch)
        .unwrap();
    assert_eq!(result, live.replace("before", "after").as_bytes());
    let drift = live.replace("before", "external");
    assert!(matches!(
        CodexAdapter.render_patch(Some(drift.as_bytes()), &plan.patch),
        Err(Error::ConcurrentWrite)
    ));
}

#[test]
fn app_managed_entries_cannot_be_patched_even_by_inverse_edits() {
    let entries = Entries::from([("NODE_REPL".into(), json!({"command":"fixture"}))]);
    let owner = Default::default();
    let empty = Entries::new();
    let target = CodexAdapter.target("config.toml".into(), &empty, &owner);
    let plan = target.sync(entries.clone(), &Default::default()).unwrap();
    let inverse = CodexAdapter
        .target("config.toml".into(), &entries, &plan.patch.after)
        .rollback(&plan.patch)
        .unwrap();
    for patch in [plan.patch, inverse.patch] {
        assert!(matches!(
            CodexAdapter.render_patch(None, &patch),
            Err(Error::InvalidCollision)
        ));
    }
}

#[test]
fn r1_warn_002_cas_forgets_removed_toggle() {
    let raw = "[mcp_servers.github]\ncommand='old'\nenabled=false\n";
    let entries = CodexAdapter.read_entries(Some(raw.as_bytes())).unwrap();
    let plan = CodexAdapter
        .plan(
            "config.toml".into(),
            &entries,
            &Default::default(),
            Entries::from([("github".into(), json!({"command":"fixture"}))]),
            &BTreeMap::from([("github".into(), Resolution::Takeover)]),
        )
        .unwrap();
    let live = raw.replace("enabled=false\n", "");
    let updated = CodexAdapter
        .render_patch(Some(live.as_bytes()), &plan.patch)
        .unwrap();
    assert!(!String::from_utf8(updated).unwrap().contains("enabled"));
}
