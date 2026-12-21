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

fn as_crlf(input: &str) -> String {
    input.replace("\r\n", "\n").replace('\n', "\r\n")
}

#[test]
fn crlf_fixture_conversion_is_idempotent() {
    let input = "[mcp_servers.github]\r\ncommand = 'fixture'\r\n";
    let converted = as_crlf(input);
    assert_eq!(converted, input);
    assert!(!converted.contains("\r\r\n"));
    assert!(matches!(
        CodexAdapter.read_entries(Some(b"[mcp_servers.github]\r\r\ncommand = 'fixture'\r\n")),
        Err(Error::UnsupportedTargetShape)
    ));
}

#[test]
fn rebases_live_toggle_and_tool_policy_without_reformatting() {
    let fixture = include_str!("fixtures/codex/config.toml");
    for raw in [fixture.replace("\r\n", "\n"), as_crlf(fixture)] {
        assert_rebase_preserves_formatting(&raw);
    }
}

fn assert_rebase_preserves_formatting(raw: &str) {
    let temp = tempfile::tempdir().unwrap();
    let paths = HostPaths::resolve(&HostEnv::isolated(temp.path())).unwrap();
    let path = CodexAdapter.target_path(&paths).unwrap();
    assert!(path.ends_with(".codex/config.toml"));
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

fn deletion_after_journal(previous: &str, toggle: &str) {
    use hub_core::state::{Journal, Store};
    let temp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let paths = HostPaths::resolve(&HostEnv::isolated(temp.path())).unwrap();
    let path = CodexAdapter.target_path(&paths).unwrap();
    let store = Store::open(&paths).unwrap();
    let base = "[mcp_servers.github]\ncommand = \"fixture\"\n";
    let original = format!("{base}{previous}");
    let entries = CodexAdapter
        .read_entries(Some(original.as_bytes()))
        .unwrap();
    let owner = CodexAdapter
        .plan(
            path.clone(),
            &entries,
            &Default::default(),
            entries.clone(),
            &BTreeMap::from([("github".into(), Resolution::Takeover)]),
        )
        .unwrap()
        .patch
        .after;
    let prepare = |raw: &str| {
        let snapshot = Some(raw.as_bytes());
        let entries = CodexAdapter.read_entries(snapshot).unwrap();
        let mut patch = CodexAdapter
            .plan(
                path.clone(),
                &entries,
                &owner,
                Entries::new(),
                &BTreeMap::new(),
            )
            .unwrap()
            .patch;
        CodexAdapter.prepare_patch(snapshot, &mut patch).unwrap();
        let journal = Journal::new(vec![patch]).unwrap();
        store.record(&journal).unwrap();
        store.journal(&journal.tx_id).unwrap().files.remove(0)
    };
    let first = prepare(&original);
    let live = format!("{base}{toggle}");
    assert!(matches!(
        CodexAdapter.render_patch(Some(live.as_bytes()), &first),
        Err(Error::ConcurrentWrite)
    ));
    let retry = prepare(&live);
    let deleted = CodexAdapter
        .render_patch(Some(live.as_bytes()), &retry)
        .unwrap();
    assert!(deleted.is_empty());
    let inverse = CodexAdapter
        .target(path, &Entries::new(), &retry.after)
        .rollback(&retry)
        .unwrap();
    assert_eq!(
        CodexAdapter
            .render_patch(Some(&deleted), &inverse.patch)
            .unwrap(),
        live.as_bytes()
    );
}

#[test]
fn r2_block_002_toggle_changed_since_journal() {
    deletion_after_journal("enabled = true\n", "enabled = false\n");
}

#[test]
fn r2_block_002_toggle_removed_since_journal() {
    deletion_after_journal("enabled = true\n", "");
}

#[test]
fn r2_block_002_toggle_added_since_journal() {
    deletion_after_journal("", "enabled = false\n");
}
