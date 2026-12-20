use super::*;
use serde_json::json;

#[test]
fn unmanaged_output_and_nested_maps() {
    let raw = json!({"mcpServers":{"unmanaged":{"env":{"SAFE":"canary","X":42},"headers":{"Authorization":"canary"},"http_headers":{"X":{"a":"canary"}},"args":["--api-key","canary","--password=canary","-H","X-Key: canary"],"url":"https://me:canary@example.invalid/mcp?q=canary&r=canary"}}});
    let out = json(&raw);
    assert_eq!(out["mcpServers"]["unmanaged"]["env"]["X"], MASK);
    assert!(!out.to_string().contains("canary"));
    assert!(raw.to_string().contains("canary"));

    let raw = r#"[mcp_servers.other]
args = ["--token", "canary", "-H=canary"]
headers = { A = "canary" }
http_headers.B = "canary"
more = [{env={X="canary"}}]
url = "https://me:canary@example.invalid/mcp?q=canary&r=canary"
[mcp_servers.other.env]
API = "canary" # canary
"#;
    let safe = toml_str(raw);
    assert!(!safe.contains("canary"));
    assert!(safe.contains("me:<REDACTED>@example.invalid/mcp?q=<REDACTED>&r=<REDACTED>"));
    assert_eq!(
        safe.parse::<DocumentMut>().unwrap()["mcp_servers"]["other"]["env"]["API"].as_str(),
        Some(MASK)
    );
    assert_eq!(toml_str("env = { X = 'canary'"), MASK);
}

#[test]
fn cli_patterns_and_benign_options() {
    for flag in [
        "-H",
        "--header",
        "--api-key",
        "--client-token-file",
        "--secret",
        "--passphrase",
        "--auth-mode",
    ] {
        let raw = json!({"args":[flag,"canary",format!("{flag}=canary")]});
        assert!(!json(&raw).to_string().contains("canary"));
        assert!(!text(&format!("+ {flag} 'canary value'")).contains("canary"));
    }
    for prefix in ["sk-", "ghp_", "github_pat_", "xoxb-", "lin_api_", "Bearer "] {
        let value = format!("{prefix}canary");
        assert_eq!(json(&json!([value])), json!([MASK]));
        assert!(!text(&format!("+ {value}")).contains("canary"));
    }
    for prefix in ["", "-", "--"] {
        for suffix in ["", "=", "=="] {
            let token = format!("{prefix}a1b2c3d4e5f6g7h8i9j0k1l2{suffix}");
            assert_eq!(json(&json!([token])), json!([MASK]));
            assert_eq!(text(&token), MASK);
        }
    }
    let options = json!([
        "--max-old-space-size=4096",
        "--max_old_space_size=4096",
        "--http2-max-session-memory",
        "--path",
        "/opt/example"
    ]);
    assert_eq!(json(&options), options);
    for v in options.as_array().unwrap() {
        assert_eq!(text(v.as_str().unwrap()), v.as_str().unwrap())
    }
}

#[test]
fn diff_and_connection_strings() {
    for scheme in [
        "postgres",
        "postgresql",
        "mysql",
        "redis",
        "rediss",
        "mongodb",
        "mongodb+srv",
        "https",
    ] {
        let raw = format!("- {scheme}://user:canary@host/db?a=canary&b=canary");
        assert_eq!(
            text(&raw),
            format!("- {scheme}://user:{MASK}@host/db?a={MASK}&b={MASK}")
        );
    }
    for raw in [
        r#"+ "env": {"A":"canary"}"#,
        "- http_headers = { B = 'canary' }",
        r#"+ "args": ["--auth", "canary"]"#,
        "+ https://canary@host/path",
        "https://user:can'ary@host/db?param=can'ary",
        "https://host/db?param=abc'canary",
        r#"- --api-key="canary data""#,
        "+ [servers.demo.env]\n+ TEST = 'canary'",
        "+ env.NAME = 'canary'",
        "https://[::1]/?x=canary,canary",
    ] {
        assert!(!text(raw).contains("canary"));
    }
}

#[test]
fn r1_block_001_short_forms_and_diff_state() {
    for value in ["-HX-Test: canary", "-pcanary", "-Hcanary", "-ucanary"] {
        assert!(!json(&json!({"args":[value]}))
            .to_string()
            .contains("canary"));
        assert!(!toml_str(&format!("args = ['{value}']")).contains("canary"));
        assert!(!text(&format!("+ \"{value}\"")).contains("canary"));
    }
    for raw in ["+--token\n+canary", "---token\n-canary"] {
        assert!(!text(raw).contains("canary"));
    }
    for prefix in ["+", "-", " "] {
        let input = format!("{prefix} \"--token\",\n{prefix} \"canary\"");
        assert!(!text(&input).contains("canary"));
    }
    assert!(!text("- \"--token\",\n+ \"--pass\",\n- \"canary\",\n+ \"canary\"").contains("canary"));
}

#[test]
fn r1_block_002_opaque_before_flags_and_url_fragments() {
    for (raw, secret) in [
        ("--a1b2keyc3d4e5f6g7h8i9j0k1l2==", "a1b2key"),
        ("QWERTYUIOPASDFGHJKLZXCVB", "QWERTY"),
        ("qwertyuiopasdfghjklzxcvb", "qwerty"),
        ("https://example.invalid/cb#access_token=canary", "canary"),
        ("https://user:canary%40%3A@example.invalid/path", "canary"),
    ] {
        assert!(!json(&json!({"args":[raw]})).to_string().contains(secret));
        assert!(!toml_str(&format!("args = ['{raw}']")).contains(secret));
        assert!(!text(raw).contains(secret));
    }
}
