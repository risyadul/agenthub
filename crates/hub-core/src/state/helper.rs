//! One grammar for generated commands and their journal allowlist. Absolute
//! paths may be long opaque strings which ordinary argv redaction rejects.
use crate::{config::validate_id, state::HarnessId, Error};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;

fn path(value: &str) -> bool {
    Path::new(value).is_absolute()
        && !value.contains(char::is_control)
        && !value.contains("${")
        && !value.contains("://")
}

/// A stale command must never receive the credentials of a replacement
/// endpoint, even when its ID and installation directory are unchanged.
pub fn binding(harness: HarnessId, id: &str, url: &str) -> Result<String, Error> {
    // Plugin deduplication folds a trailing slash, but the server can
    // authorize those routes independently. Hash the exact validated URL.
    validate_id(id)?;
    if !crate::redact::public_endpoint(url) {
        return Err(Error::InvalidServer);
    }
    let key = format!("{}\0{id}\0{url}", harness.name());
    Ok(format!("{:x}", Sha256::digest(key.as_bytes())))
}

pub(crate) fn stdio(entry: &Value) -> bool {
    let Some(exe) = entry["command"].as_str().filter(|v| path(v)) else {
        return false;
    };
    if Path::new(exe).file_stem().is_none_or(|s| s != "agenthub") {
        return false;
    }
    let Some(args) = entry["args"].as_array() else {
        return false;
    };
    args.iter()
        .map(Value::as_str)
        .collect::<Option<Vec<_>>>()
        .is_some_and(|args| {
            matches!(args.as_slice(),
        ["run-mcp",id,"--data-dir",dir,"--harness","claude"|"codex"|"antigravity"]
        if validate_id(id).is_ok() && path(dir))
        })
}

#[cfg(unix)]
fn quote(arg: &str) -> Result<String, Error> {
    Ok(format!("'{}'", arg.replace('\'', "'\\''")))
}

#[cfg(windows)]
fn quote(arg: &str) -> Result<String, Error> {
    // cmd expands percent and delayed-expansion variables even in quotes.
    // Reject shell operators and PowerShell interpolation as well.
    if arg.contains(['"', '%', '!', '^', '&', '|', '<', '>', '(', ')', '`', '$'])
        || arg.ends_with('\\')
    {
        return Err(Error::InvalidDestination);
    }
    Ok(format!("\"{arg}\""))
}

pub fn header_command(exe: &str, args: &[&str]) -> Result<String, Error> {
    if !path(exe)
        || !matches!(args,
        ["mcp-headers",id,"--data-dir",dir,"--harness","claude"|"codex","--binding",digest]
        if validate_id(id).is_ok() && path(dir) && digest.len()==64 && digest.bytes().all(|b|b.is_ascii_hexdigit()))
    {
        return Err(Error::InvalidDestination);
    }
    Ok(std::iter::once(exe)
        .chain(args.iter().copied())
        .map(quote)
        .collect::<Result<Vec<_>, _>>()?
        .join(" "))
}

pub(crate) fn headers(entry: &Value, harness: HarnessId) -> bool {
    let key = match harness {
        HarnessId::Claude => "headersHelper",
        HarnessId::Codex => "http_headers_helper",
        _ => return false,
    };
    let (Some(command), Some(url)) = (entry[key].as_str(), entry["url"].as_str()) else {
        return false;
    };
    #[cfg(unix)]
    let q = '\'';
    #[cfg(windows)]
    let q = '"';
    let Some(inner) = command.strip_prefix(q).and_then(|s| s.strip_suffix(q)) else {
        return false;
    };
    let words = inner
        .split(&format!("{q} {q}"))
        .map(|word| {
            #[cfg(unix)]
            return word.replace("'\\''", "'");
            #[cfg(windows)]
            word.to_owned()
        })
        .collect::<Vec<_>>();
    let Some((exe, args)) = words.split_first() else {
        return false;
    };
    let [_, id, _, _, _, name, _, digest] = args else {
        return false;
    };
    name == harness.name()
        && binding(harness, id, url).is_ok_and(|value| value == *digest)
        && Path::new(exe).file_stem().is_some_and(|s| s == "agenthub")
        && header_command(exe, &args.iter().map(String::as_str).collect::<Vec<_>>())
            .is_ok_and(|s| s == command)
}
