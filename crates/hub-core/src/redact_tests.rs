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

fn assert_hidden_everywhere(input: &str, secret: &str) {
    let scalar = toml_edit::value(input);
    let data = format!("value = {scalar}\nargs = ['sh', '-c', {scalar}]\n");
    let safe = toml_str(&data).parse::<DocumentMut>().unwrap();
    let representations = [
        text(input),
        json(&json!(input)).as_str().unwrap().to_owned(),
        json(&json!({"args":["sh","-c",input]}))["args"][2]
            .as_str()
            .unwrap()
            .to_owned(),
        safe["value"].as_str().unwrap().to_owned(),
        safe["args"][2].as_str().unwrap().to_owned(),
    ];
    let exposed: Vec<_> = [
        "text",
        "JSON scalar",
        "JSON args",
        "TOML scalar",
        "TOML args",
    ]
    .into_iter()
    .zip(representations)
    .filter_map(|(label, s)| s.contains(secret).then_some(label))
    .collect();
    assert!(exposed.is_empty(), "unmasked representations: {exposed:?}");
}

#[test]
fn r2_block_001_compact_removal_preserves_addition_state() {
    assert_hidden_everywhere(" --token\n-previous\n+canary", "canary");
}

#[test]
fn r2_block_001_removal_only_hunk() {
    for input in ["--H\n-canary", "--p\n-canary", "--u\n-canary"] {
        assert_hidden_everywhere(input, "canary");
    }
}

#[test]
fn r2_block_001_embedded_shell_arguments() {
    for input in [
        "mysql -pcanary",
        "curl -HX-Test:canary",
        "curl -uuser:canary",
        "mysql '-pcanary'",
        "curl \"-HX-Test: canary\"",
    ] {
        assert_hidden_everywhere(input, "canary");
    }
}

#[test]
fn r2_block_002_leading_plus_is_part_of_base64() {
    let candidate = "+QWERTYUIOPASDFGHJKLZXCV";
    assert_eq!(candidate.len(), 24);
    assert_hidden_everywhere(candidate, &candidate[1..]);
    assert_eq!(text(candidate), MASK);
    assert_hidden_everywhere("+ --token\n+canary", "canary");
    assert_eq!(text("+foo"), "+foo");
}

#[test]
fn r2_benign_options_survive_both_interpretations() {
    for option in [
        "--max-old-space-size=4096",
        "--max_old_space_size=4096",
        "--http2-max-session-memory",
        "--path",
    ] {
        for prefix in ["", "+", "-", "+ ", "- "] {
            let line = format!("{prefix}{option}");
            assert_eq!(text(&line), line);
            assert_eq!(json(&json!(line)), json!(line));
            let out = toml_str(&format!("example = '{line}'"));
            assert_eq!(
                out.parse::<DocumentMut>().unwrap()["example"].as_str(),
                Some(line.as_str())
            );
        }
    }
    for input in [
        "--H canary",
        "--pcanary",
        "--token\ncanary",
        "+--token\n-previous\n+canary",
        "--H\n-previous\n--H\n-canary",
    ] {
        assert_hidden_everywhere(input, "canary");
    }
}

#[test]
fn r3_block_009_multiline_secret_arguments() {
    let mut leaks = Vec::new();
    for flag in ["--token=", "--api-key=", "--password=", "-p", "-H", "-u"] {
        let arg = format!("{flag}first\ncanary");
        let data = json(&json!({"args": [arg]}));
        let source = format!(r#"args = ["{flag}first\ncanary"]"#);
        let doc = toml_str(&source).parse::<DocumentMut>().unwrap();
        for (format, value) in [
            ("JSON", data["args"][0].as_str().unwrap()),
            ("TOML", doc["args"][0].as_str().unwrap()),
        ] {
            for fragment in ["first", "canary"] {
                if value.contains(fragment) {
                    leaks.push((format, flag, fragment));
                }
            }
        }
    }
    assert!(leaks.is_empty(), "unmasked argument fragments: {leaks:?}");
}

#[test]
fn r3_block_009_pending_values_and_multiline_diffs() {
    let diff = " --token\n-previous\n+canary\n+visible";
    let args = json!({"args": ["--token", "first\ncanary", diff, "--path"]});
    let data = json(&args);
    let source = r#"args = ["--token", "first\ncanary", " --token\n-previous\n+canary\n+visible", "--path"]"#;
    let doc = toml_str(source).parse::<DocumentMut>().unwrap();
    let safe_diff = text(diff);
    assert!(!safe_diff.contains("canary"));
    assert!(safe_diff.contains("+visible"));
    for (i, expected) in ["--token", MASK, &safe_diff, "--path"].iter().enumerate() {
        assert_eq!(data["args"][i].as_str(), Some(*expected));
        assert_eq!(doc["args"][i].as_str(), Some(*expected));
    }
}

#[test]
fn server_urls_require_a_complete_credential_free_endpoint() {
    for endpoint in [
        "https://example.invalid/<tenant>/mcp?token=SYNTHETIC_EXAMPLE",
        "https://example.invalid/mcp?token=SYNTHETIC_EXAMPLE",
        "https://user:SYNTHETIC_EXAMPLE@example.invalid/mcp",
        "https://example.invalid/partial path",
        "https://example.invalid/%ZZ",
        "https://[::1]:65536/mcp",
        "https:///missing-host",
        MASK,
    ] {
        let entry = json!({"serverUrl":endpoint});
        assert_eq!(json(&entry)["serverUrl"], MASK);
        assert!(!crate::state::safe_entry(&entry));
    }
    for endpoint in [
        "http://localhost:8080/mcp",
        "https://example.invalid/a%20b",
        "http://[::1]/mcp",
    ] {
        assert!(crate::state::safe_entry(&json!({"serverUrl":endpoint})));
    }
}

#[test]
fn adopt_r1_block_001_assignments_and_expansions() {
    let marker = format!("sample{}", std::process::id());
    for key in ["Pwd", "cookie", "signature", "bearer", "private"] {
        for item in [
            format!("Host=db;{key}={marker};"),
            format!("\u{24}{{DB_{key}:-{marker}}}"),
        ] {
            assert_hidden_everywhere(&item, &marker);
            assert!(!text(&format!("+ {item}")).contains(&marker));
            assert!(!safe_inline(&item, true));
        }
    }
    for option in ["--http2-max-session-memory", "--access-mode=read"] {
        assert_eq!(text(option), option);
        assert!(safe_inline(option, true));
    }
}

#[test]
fn adopt_r1_block_001_single_dash_values() {
    let marker = format!("sample{}", std::process::id());
    for flag in ["-api-key", "-token", "-secret", "-password"] {
        assert!(!json(&json!({"args":[flag,&marker]}))
            .to_string()
            .contains(&marker));
        assert!(!toml_str(&format!("args = ['{flag}', '{marker}']")).contains(&marker));
        for side in ["+", "-"] {
            assert!(!text(&format!("{side} {flag}\n{side} {marker}")).contains(&marker));
        }
        assert!(!safe_inline(flag, true));
    }
}

#[test]
fn r1_block_004_long_option_separator_needs_a_value() {
    for arg in ["--abc2_defghijkl_mnopqs=", "--abc2_defghijkl_mnopqs=="] {
        assert!(!super::safe_inline(arg, true));
        assert!(text(arg) != arg);
    }
    let assigned = "--abc2_defghijkl_mnopqs=4096";
    assert!(super::safe_inline(assigned, true));
    assert_eq!(text(assigned), assigned);
}

#[test]
fn r2_block_004_assignment_values_are_checked_independently() {
    for arg in [
        "--abc2_defghijkl_mnopqs=",
        "--abc2_defghijkl_mnopqs==",
        "--diagnostic_output_directory=abcd_EFGH_12345678901234",
        "--diagnostic_output_directory=-pfixture",
        "--diagnostic_threshold_offset=--token",
    ] {
        assert!(!safe_inline(arg, true));
        assert!(text(arg) != arg);
        assert!(!json(&json!({"args":[arg]})).to_string().contains(arg));
    }
    for arg in [
        "--max_old_space_size=4096",
        "--diagnostic_output_directory=/tmp",
        "--diagnostic_threshold_offset=-1",
    ] {
        assert!(safe_inline(arg, true));
        assert_eq!(text(arg), arg);
        assert_eq!(json(&json!({"args":[arg]})), json!({"args":[arg]}));
    }
}

fn check_assigned_credentials(option: &str) {
    for value in [
        "-pfixture",
        "-ufixture",
        "-Hfixture",
        "PWD=fixture",
        "--arg=-pfixture",
    ] {
        let arg = format!("{option}={value}");
        assert_hidden_everywhere(&arg, "fixture");
        assert!(!safe_inline(&arg, true));
    }
    for value in ["/tmp", "-1"] {
        let arg = format!("{option}={value}");
        assert!(safe_inline(&arg, true));
        assert_eq!(text(&arg), arg);
    }
}

#[test]
fn r3_block_004_one_word_assignment() {
    check_assigned_credentials("--arg");
}

#[test]
fn r3_block_004_two_component_assignment() {
    check_assigned_credentials("--extra-arg");
    check_assigned_credentials("--Extra_Arg2");
}

#[test]
fn r3_block_004_checks_both_sides_for_opaque_tokens() {
    let opaque = "abcd_EFGH_12345678901234";
    for arg in [format!("--{opaque}=/tmp"), format!("--arg={opaque}")] {
        assert!(!safe_inline(&arg, true));
        assert_hidden_everywhere(&arg, opaque);
    }
}
