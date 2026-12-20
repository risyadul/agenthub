//! Output-only copies. Redact whole structures *before* formatting or diffing:
//! a detached line like "A = 1" has lost the enclosing env/header context.
use regex::{Captures, Regex};
use serde_json::Value as Json;
use std::sync::LazyLock;
use toml_edit::{DocumentMut, Item, Table, Value};

const PREFIXES: [&str; 5] = ["sk-", "ghp_", "github_pat_", "xoxb-", "lin_api_"];
pub const MASK: &str = "<REDACTED>";

fn sensitive_map(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "env" | "headers" | "http_headers" | "httpheaders" | "secret_env" | "secret_headers"
    )
}

fn flag_name(arg: &str) -> &str {
    arg.split(['=', ' ', '\t', '\r', '\n']).next().unwrap()
}

fn secret_flag(flag: &str) -> bool {
    if matches!(flag, "-H" | "-p" | "-u") {
        return true;
    }
    let Some(name) = flag.strip_prefix("--").or_else(|| flag.strip_prefix('-')) else {
        return false;
    };
    let name = name.to_ascii_lowercase();
    name.starts_with("auth")
        || [
            "key",
            "token",
            "secret",
            "pass",
            "credential",
            "cookie",
            "bearer",
            "pwd",
            "signature",
            "header",
        ]
        .iter()
        .any(|part| name.contains(part))
}

// The exception is only for option names. A trailing '=' without an
// assignment value can be padding on an opaque token.
static LONG_OPTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^--[a-z]+[0-9]{0,2}([-_][a-z]+){2,}$").unwrap());

fn opaque(word: &str) -> bool {
    word.len() >= 24
        && !LONG_OPTION.is_match(word)
        && WORD.find(word).is_some_and(|m| m.as_str() == word)
}

static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z0-9_+/-]+={0,2}").unwrap());
static URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"[A-Za-z][A-Za-z0-9+.-]*://[^ \t\r\n"<>]+"#).unwrap());
static BEARER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i-u:\bbearer)[ \t]+").unwrap());

// Match the assignment grammar in ui/src/lib/stdio.ts. LONG_OPTION only
// exempts known name shapes from opacity checks. Never strip an unchecked
// name, or a separator that could be terminal padding.
fn checked_operand(mut arg: &str) -> Option<&str> {
    static OPTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^--[A-Za-z][A-Za-z0-9_-]*$").unwrap());
    while let Some((name, value)) = arg.split_once('=') {
        if !OPTION.is_match(name) || value.is_empty() || value.starts_with('=') {
            break;
        }
        if secret_flag(name) || sensitive_word(name) {
            return None;
        }
        if secret_flag(flag_name(value)) || attached_short(value) {
            return None;
        }
        arg = value;
    }
    Some(arg)
}

fn sensitive_word(token: &str) -> bool {
    opaque(token)
        || PREFIXES
            .iter()
            .any(|p| token.trim_start_matches('-').starts_with(p))
}

fn sensitive_segment(segment: &str) -> bool {
    WORD.find_iter(segment)
        .any(|word| sensitive_word(word.as_str()))
}

fn sensitive_path(path: &str) -> bool {
    // Keep the whole-path opaque check for base64 containing slashes.
    sensitive_segment(path)
        || path
            .split('/')
            .any(|s| sensitive_segment(s) || sensitive_assignment(s))
}

fn masked_path(path: &str) -> &str {
    if sensitive_path(path) {
        MASK
    } else {
        path
    }
}

// Mask the entire expression for sensitive shell parameters, including
// non-assigning defaults and alternate values. Outside braces, require an
// assignment or colon operator so ordinary hyphenated words remain usable.
fn sensitive_assignment(input: &str) -> bool {
    static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
        let name =
            "(?:key|token|secret|pass|auth|credential|header|pwd|cookie|signature|bearer|private)";
        let expansion = format!(r"\$\{{[!#]?[a-z0-9_]*{name}");
        let assignment =
            format!(r#"{name}[a-z0-9_.-]*(?:\[[a-z0-9_]+\])?["']?[ \t]*(?:\+?=|:[=+?-])"#);
        Regex::new(&format!("(?i-u:{expansion}|{assignment})")).unwrap()
    });
    ASSIGNMENT.is_match(input)
}

// The slash joins two independently checked npm names. The complete
// argument can be long enough to trip the generic opaque-token rule.
fn safe_package(input: &str) -> bool {
    static PACKAGE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9._-]*/[a-z0-9][a-z0-9._-]*$").unwrap());
    // Only admit exact numeric pins. A tag or arbitrary suffix could
    // otherwise smuggle credentials past the package exception.
    static PIN: LazyLock<Regex> = LazyLock::new(|| {
        let component = "(?:0|[1-9][0-9]{0,8})";
        Regex::new(&format!(r"^{component}\.{component}\.{component}$")).unwrap()
    });
    let Some(scoped) = input.strip_prefix('@') else {
        return false;
    };
    let package = match scoped.split_once('@') {
        Some((package, version)) if PIN.is_match(version) => package,
        Some(_) => return false,
        None => scoped,
    };
    PACKAGE.is_match(package) && !package.split('/').any(sensitive_segment)
}

pub(crate) fn safe_inline(input: &str, argument: bool) -> bool {
    if input.contains(['\r', '\n'])
        || MAP.is_match(input)
        || BEARER.is_match(input)
        || sensitive_assignment(input)
    {
        return false;
    }
    if argument && input.starts_with('@') && input.contains('/') {
        return safe_package(input);
    }
    if input.split_ascii_whitespace().any(|part| {
        let part = part.trim_matches(['\'', '"']);
        let flag = flag_name(part);
        secret_flag(flag)
            || attached_short(part)
            || (flag != "--path"
                && !LONG_OPTION.is_match(flag)
                && part
                    .strip_prefix(['+', '-'])
                    .is_some_and(|s| attached_short(s) || secret_flag(flag_name(s))))
    }) {
        return false;
    }
    let Some(input) = checked_operand(input) else {
        return false;
    };
    if let Some((scheme, rest)) = input.split_once("://") {
        if sensitive_segment(scheme)
            || input.contains(['@', '?', '#'])
            || input.contains(char::is_whitespace)
            || input.matches("://").count() != 1
        {
            return false;
        }
        let end = rest.find('/').unwrap_or(rest.len());
        return !sensitive_path(&rest[end..]);
    }
    !sensitive_segment(input)
}

fn url(input: &str) -> String {
    let (scheme, rest) = input.split_once("://").unwrap();
    if rest.contains("://") {
        return MASK.into();
    }
    let rest = rest.split('#').next().unwrap();
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let mut output = format!("{scheme}://");
    if let Some((userinfo, host)) = authority.rsplit_once('@') {
        if let Some((user, _)) = userinfo.split_once(':') {
            output.push_str(&words(user));
            output.push(':');
        }
        output.push_str(MASK);
        output.push('@');
        output.push_str(host);
    } else {
        output.push_str(authority);
    }
    if let Some((base, query)) = path.split_once('?') {
        output.push_str(masked_path(base));
        output.push('?');
        for part in query.split_inclusive(['&', ';']) {
            let param = part.trim_end_matches(['&', ';']);
            if let Some((name, _)) = param.split_once('=') {
                output.push_str(name);
                output.push('=');
            }
            output.push_str(MASK);
            output.push_str(&part[param.len()..]);
        }
    } else {
        output.push_str(masked_path(path));
    }
    output
}

fn words(input: &str) -> String {
    WORD.replace_all(input, |m: &Captures<'_>| {
        let token = &m[0];
        if sensitive_word(token) {
            MASK.to_owned()
        } else {
            token.to_owned()
        }
    })
    .into_owned()
}

fn scalar(input: &str) -> String {
    if BEARER.is_match(input) || PREFIXES.iter().any(|p| input.starts_with(p)) {
        return MASK.into();
    }
    let Some(value) = checked_operand(input) else {
        return MASK.into();
    };
    let mut output = input[..input.len() - value.len()].to_owned();
    let input = value;
    let mut start = 0;
    for found in URL.find_iter(input) {
        output.push_str(&words(&input[start..found.start()]));
        output.push_str(&url(found.as_str()));
        start = found.end();
    }
    output.push_str(&words(&input[start..]));
    output
}

fn attached_short(arg: &str) -> bool {
    ["-H", "-p", "-u"]
        .iter()
        .any(|prefix| arg.starts_with(prefix) && arg.len() > prefix.len())
}

#[derive(Default)]
struct Arguments {
    hide_next: bool,
}
impl Arguments {
    // Array entries already have argument boundaries, but an entry may
    // itself contain a command, a quoted value, or a compact diff.
    fn structured(&mut self, arg: &str) -> String {
        if arg.contains('\n') {
            // Newlines inside a sensitive argv element belong to its value.
            // Only ordinary text should be split into separate diff lines.
            if std::mem::take(&mut self.hide_next)
                || secret_flag(flag_name(arg))
                || attached_short(arg)
            {
                return MASK.into();
            }
            return text(arg);
        }
        let safe = self.next(arg);
        if safe == arg && arg.starts_with(['+', '-']) {
            text(arg)
        } else {
            safe
        }
    }

    fn next(&mut self, arg: &str) -> String {
        let name = flag_name(arg);
        let flag = secret_flag(name);
        let hide = std::mem::replace(
            &mut self.hide_next,
            flag && (name == arg || arg.strip_prefix(name) == Some("=")),
        );
        if hide || sensitive_assignment(arg) || opaque(arg) || opaque(name) || attached_short(arg) {
            return MASK.into();
        }
        if flag && name != arg {
            return format!("{name}={MASK}");
        }
        // A structured argument may itself contain a shell command.
        if arg.contains(char::is_whitespace)
            && arg.split_ascii_whitespace().any(|part| {
                let part = part.trim_matches(['\'', '"']);
                attached_short(part) || secret_flag(part.split('=').next().unwrap())
            })
        {
            return MASK.into();
        }
        scalar(arg)
    }
}

// Harness URLs must match in full. The free-text matcher intentionally
// stops at delimiters, which is unsafe for a structured field. Admit only
// HTTP(S) endpoints without userinfo, query strings or fragments.
pub(crate) fn public_endpoint(value: &str) -> bool {
    static ENDPOINT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"\Ahttps?://(?:",
            r"(?<host>[A-Za-z0-9.-]+)|\[(?<ip>[A-Fa-f0-9:.]+)\])",
            r"(?::(?<port>[0-9]+))?",
            r"(?:/(?:[A-Za-z0-9._~!$&'()*+,;=:/-]|%[0-9a-fA-F]{2})*)?\z"
        ))
        .unwrap()
    });
    let Some(parts) = ENDPOINT.captures(value) else {
        return false;
    };
    if parts
        .name("port")
        .is_some_and(|port| port.as_str().parse::<u16>().is_err())
    {
        return false;
    }
    if let Some(ip) = parts.name("ip") {
        return ip.as_str().parse::<std::net::Ipv6Addr>().is_ok();
    }
    let host = &parts["host"];
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.bytes().all(|b| b == b'.' || b.is_ascii_digit()) {
        return host.parse::<std::net::Ipv4Addr>().is_ok();
    }
    host.len() <= 253
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len()) && !label.starts_with('-') && !label.ends_with('-')
        })
}

fn json_item(value: &mut Json, field: &str) {
    if field == "serverUrl" && !value.as_str().is_some_and(public_endpoint) {
        *value = MASK.into();
        return;
    }
    if sensitive_map(field) {
        if let Json::Object(map) = value {
            for v in map.values_mut() {
                *v = MASK.into()
            }
        } else {
            *value = MASK.into()
        }
        return;
    }
    match value {
        Json::Object(map) => {
            for (key, v) in map {
                json_item(v, key)
            }
        }
        Json::Array(array) => {
            let mut args = Arguments::default();
            for v in array {
                if let Json::String(s) = v {
                    if field == "args" && s.starts_with('@') && s.contains('/') {
                        if std::mem::take(&mut args.hide_next) || !safe_package(s) {
                            *s = MASK.into();
                        }
                    } else {
                        *s = args.structured(s)
                    }
                } else if std::mem::take(&mut args.hide_next) {
                    *v = MASK.into()
                } else {
                    json_item(v, "")
                }
            }
        }
        Json::String(s) => *s = text(s),
        _ => (),
    }
}

pub fn json(input: &Json) -> Json {
    let mut output = input.clone();
    json_item(&mut output, "");
    output
}

// Rebuild the display document without source decorations. Comments can
// themselves contain secrets and do not belong in a status/API representation.
fn toml_table(table: &Table, mask: bool) -> Table {
    table
        .iter()
        .map(|(name, item)| {
            let safe = if mask {
                toml_edit::value(MASK)
            } else if let Some(t) = item.as_table() {
                Item::Table(toml_table(t, sensitive_map(name)))
            } else if let Some(v) = item.as_value() {
                Item::Value(toml_value(v, sensitive_map(name)))
            } else if let Some(array) = item.as_array_of_tables() {
                Item::ArrayOfTables(
                    array
                        .iter()
                        .map(|t| toml_table(t, sensitive_map(name)))
                        .collect(),
                )
            } else {
                Item::None
            };
            (name, safe)
        })
        .collect()
}

fn toml_value(value: &Value, mask: bool) -> Value {
    if let Value::InlineTable(table) = value {
        return Value::InlineTable(
            table
                .iter()
                .map(|(k, v)| {
                    (
                        k,
                        if mask {
                            Value::from(MASK)
                        } else {
                            toml_value(v, sensitive_map(k))
                        },
                    )
                })
                .collect(),
        );
    }
    if mask {
        return MASK.into();
    }
    match value {
        Value::Array(array) => {
            let mut args = Arguments::default();
            Value::Array(
                array
                    .iter()
                    .map(|v| {
                        if let Some(s) = v.as_str() {
                            args.structured(s).into()
                        } else if std::mem::take(&mut args.hide_next) {
                            MASK.into()
                        } else {
                            toml_value(v, false)
                        }
                    })
                    .collect(),
            )
        }
        Value::String(s) => text(s.value()).into(),
        _ => {
            let mut out = value.clone();
            out.decor_mut().clear();
            out
        }
    }
}

pub fn toml(input: &DocumentMut) -> DocumentMut {
    DocumentMut::from(toml_table(input.as_table(), false))
}

pub fn toml_str(input: &str) -> String {
    input
        .parse::<DocumentMut>()
        .map(|doc| toml(&doc).to_string())
        .unwrap_or_else(|_| MASK.into())
}

static MAP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i-u:\b(?:env|headers|http_?headers|secret_env|secret_headers)\b)["']?[ \t]*[:=.\]]"#,
    )
    .unwrap()
});
static ARG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"[A-Za-z][A-Za-z0-9+.-]*://[^ \t\r\n"<>]+|"(?:\\.|[^"\\])*"|'[^']*'|[^ \t\r\n,"'\[\]{}]+"#).unwrap()
});

/// Free-form CLI text and diff fragments. Prefer json/toml whenever the
/// enclosing document is available. Fail closed on partial sensitive maps.
pub fn text(input: &str) -> String {
    if MAP.is_match(input) || BEARER.is_match(input) || sensitive_assignment(input) {
        return MASK.into();
    }
    // A leading sign may be part of an argument, or it may be a diff
    // marker. Keep the raw parse and both diff streams independent. A
    // removal can never consume a pending flag on the addition side.
    let mut raw = Arguments::default();
    let mut old = Arguments::default();
    let mut new = Arguments::default();
    let mut output = String::new();
    for (index, line) in input.split('\n').enumerate() {
        if index != 0 {
            output.push('\n')
        }
        let raw_pending = raw.hide_next;
        let removed_pending = old.hide_next;
        let plain = line_text(line, &mut raw);
        let (marker, body) = if line.starts_with(['+', '-', ' ']) {
            line.split_at(1)
        } else {
            ("", line)
        };
        let filtered = match marker {
            "+" => line_text(body, &mut new),
            "-" => line_text(body, &mut old),
            _ => {
                let a = line_text(body, &mut old);
                let b = line_text(body, &mut new);
                if a == b {
                    a
                } else {
                    MASK.into()
                }
            }
        };
        // A leading dash can also belong to a benign option. Disambiguate
        // only known syntax, never a pending argument on either parse.
        let option = line.split(['=', ' ', '\t']).next().unwrap();
        if filtered == body && !raw_pending && LONG_OPTION.is_match(body) && !secret_flag(body) {
            output.push_str(line);
        } else if filtered == body
            || (!removed_pending
                && (option == "--path" || LONG_OPTION.is_match(option))
                && !secret_flag(option))
        {
            output.push_str(&plain);
        } else if plain == line || plain.strip_prefix(marker) == Some(filtered.as_str()) {
            output.push_str(marker);
            output.push_str(&filtered);
        } else {
            // Both interpretations redact different spans. Echo neither.
            output.push_str(MASK);
        }
    }
    output
}

fn line_text(input: &str, args: &mut Arguments) -> String {
    // An unquoted attached header can extend past a token boundary.
    let attached = input
        .split_ascii_whitespace()
        .any(|part| attached_short(part.trim_start_matches(['"', '\''])));
    let filtered = ARG
        .replace_all(input, |m: &Captures<'_>| {
            let token = &m[0];
            let value = token.trim_matches(['"', '\'']);
            let safe = args.next(value);
            if safe == value {
                token.to_owned()
            } else {
                safe
            }
        })
        .into_owned();
    if attached {
        MASK.into()
    } else {
        filtered
    }
}

#[cfg(test)]
#[path = "redact_tests.rs"]
mod tests;
