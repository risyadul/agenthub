use hub_adapters::{
    AntigravityAdapter as Adapter, DetectedVersion, HarnessAdapter, ReloadRequirement,
};
use hub_core::{
    config::{Config, Kind},
    Error,
};
use serde_json::{json, Value};

#[test]
fn golden_jsonc_to_strict_json_preserves_siblings_and_order() {
    let lf = include_str!("fixtures/antigravity/legacy.jsonc").replace("\r\n", "\n");
    let crlf = lf.replace('\n', "\r\n");
    // The renderer emits LF regardless of the checkout. Compare exact output bytes.
    let expected = include_str!("fixtures/antigravity/expected.json").replace("\r\n", "\n");
    for input in [lf, crlf] {
        assert_strict_golden(input.as_bytes(), expected.as_bytes());
    }
}

fn assert_strict_golden(input: &[u8], expected: &[u8]) {
    let config = Config::parse(Kind::Mcp, include_str!("fixtures/antigravity/mcp.toml")).unwrap();
    let mut notices = Vec::new();
    let entries = Adapter
        .read_with_notices(Some(input), &mut notices)
        .unwrap();
    assert_eq!(notices.len(), 1);
    let desired = Adapter.desired(&config).unwrap();
    let plan = Adapter
        .plan(
            "mcp_config.json".into(),
            &entries,
            &Default::default(),
            desired,
            &Default::default(),
        )
        .unwrap();
    assert!(matches!(plan.reload, ReloadRequirement::RestartPanel));
    let output = Adapter.render_patch(Some(input), &plan.patch).unwrap();
    assert_eq!(output, expected);
    let root: Value = serde_json::from_str(std::str::from_utf8(&output).unwrap()).unwrap();
    for (id, value) in entries {
        assert_eq!(root["mcpServers"][id], value);
    }
    Adapter
        .read_with_notices(Some(&output), &mut notices)
        .unwrap();
    assert_eq!(notices.len(), 1);
}

#[test]
fn jsonc_does_not_accept_malformed_json() {
    for raw in [
        r#"{"mcpServers":{},}"#,
        r#"{"mcpServers":{}}/*"#,
        r#"{"mcpServers":{"github":1/**/2}}"#,
        r#"{"mcpServers":{"github":"unterminated}}"#,
    ] {
        assert!(matches!(
            Adapter.validate_target_shape(raw.as_bytes()),
            Err(Error::UnsupportedTargetShape)
        ));
    }
}

#[test]
fn checks_compatibility_and_retains_a_toggle_changed_after_planning() {
    let config = Config::parse(
        Kind::Mcp,
        "schema_version=1\n[servers.linear]\nurl='https://example.invalid/mcp'",
    )
    .unwrap();
    let desired = Adapter.desired(&config).unwrap();
    assert_eq!(
        desired["linear"],
        json!({"serverUrl":"https://example.invalid/mcp","timeoutSeconds":180})
    );
    let version = |patch| DetectedVersion {
        version: (1, 5, patch),
        mtime: std::time::UNIX_EPOCH,
    };
    assert!(matches!(
        Adapter.check_version(version(31), &desired),
        Err(Error::UnsupportedVersion)
    ));
    Adapter.check_version(version(32), &desired).unwrap();
    let first = Adapter
        .plan(
            "mcp_config.json".into(),
            &Default::default(),
            &Default::default(),
            desired,
            &Default::default(),
        )
        .unwrap();
    let raw = Adapter.render_patch(None, &first.patch).unwrap();
    let entries = Adapter.read_entries(Some(&raw)).unwrap();
    let mut next = entries.clone();
    next.get_mut("linear").unwrap()["timeoutSeconds"] = 12.into();
    let plan = Adapter
        .plan(
            first.patch.path,
            &entries,
            &first.patch.after,
            next,
            &Default::default(),
        )
        .unwrap();
    let mut live: Value = serde_json::from_str(std::str::from_utf8(&raw).unwrap()).unwrap();
    live["mcpServers"]["linear"]["disabled"] = true.into();
    let output = Adapter
        .render_patch(Some(live.to_string().as_bytes()), &plan.patch)
        .unwrap();
    let result: Value = serde_json::from_str(std::str::from_utf8(&output).unwrap()).unwrap();
    assert_eq!(result["mcpServers"]["linear"]["disabled"], true);
    assert_eq!(result["mcpServers"]["linear"]["timeoutSeconds"], 12);
}
