use hub_core::{
    eject::{native, Policy},
    state::{helper, HarnessId, RuntimeSpec},
    Error,
};
use serde_json::{json, Value};

// Use the helper grammar on both platforms without launching a process.
const ROOT: &str = if cfg!(windows) {
    r"C:\fixture"
} else {
    "/fixture"
};

fn headers(harness: HarnessId, bindings: Value) -> Value {
    let url = "https://example.invalid/mcp";
    let spec = RuntimeSpec::from_entry(&json!({"url":url,"secret_headers":bindings})).unwrap();
    let digest = helper::binding(harness, "demo", url).unwrap();
    let command = helper::header_command(
        &format!("{ROOT}/agenthub"),
        &[
            "mcp-headers",
            "demo",
            "--data-dir",
            ROOT,
            "--harness",
            harness.name(),
            "--binding",
            &digest,
        ],
    )
    .unwrap();
    let (helper, field) = match harness {
        HarnessId::Claude => ("headersHelper", "headers"),
        HarnessId::Codex => ("http_headers_helper", "env_http_headers"),
        _ => unreachable!(),
    };
    let live = json!({"url":url,(helper):command});
    native(
        harness,
        &live,
        &spec,
        Policy::Environment,
        false,
        |_| unreachable!(),
    )
    .unwrap()
    .unwrap()[field]
        .clone()
}

#[test]
fn r2_warn_001_normalized_keys_are_distinct() {
    let bindings = json!({"X-Token":"secret://demo/X-Token","X_Token":"secret://demo/X_Token"});
    let codex = headers(HarnessId::Codex, bindings.clone());
    assert_eq!(codex, json!({"X-Token":"X_Token","X_Token":"demo_X_Token"}));
    assert_eq!(
        headers(HarnessId::Claude, bindings),
        json!({"X-Token":"${X_Token}","X_Token":"${demo_X_Token}"})
    );
}

#[test]
fn r2_warn_001_fixed_names_reserved_before_templates_and_suffixes() {
    // All fixed names sort after the generated slot.
    let bindings = json!({"First":"secret://demo/X-Token","Last":"env://X_Token",
        "Other":"env://demo_X_Token","Reserved":"env://demo_X_Token_2"});
    let names = headers(HarnessId::Codex, bindings);
    assert_eq!(
        names,
        json!({"First":"demo_X_Token_3","Last":"X_Token",
        "Other":"demo_X_Token","Reserved":"demo_X_Token_2"})
    );
}

#[test]
fn r2_warn_001_matching_references_share_the_disambiguated_name() {
    let names = headers(
        HarnessId::Codex,
        json!({
            "A":"secret://demo/X-Token","B":"secret://demo/X_Token","C":"secret://demo/X_Token"
        }),
    );
    assert_eq!(names["B"], names["C"]);
    assert_ne!(names["A"], names["B"]);
    let shared = headers(
        HarnessId::Codex,
        json!({"A":"secret://demo/X-Token","B":"secret://demo/X-Token"}),
    );
    assert_eq!(shared, json!({"A":"X_Token","B":"X_Token"}));
}

#[test]
fn r2_warn_001_different_fixed_stdio_sources_fail_closed() {
    let live = json!({"command":format!("{ROOT}/agenthub"),
        "args":["run-mcp","demo","--data-dir",ROOT,"--harness","claude"]});
    let spec = RuntimeSpec::from_entry(&json!({"command":"runner",
        "secret_env":{"ALIAS":"env://INPUT","INPUT":"secret://demo/other"}}))
    .unwrap();
    assert!(matches!(
        native(
            HarnessId::Claude,
            &live,
            &spec,
            Policy::Environment,
            false,
            |_| unreachable!()
        ),
        Err(Error::UnsupportedBinding)
    ));
}
