//! One grammar for generated commands and their journal allowlist. Absolute
//! paths may be long opaque strings which ordinary argv redaction rejects.
use crate::{config::validate_id, Error};
use serde_json::Value;
use std::path::Path;

fn path(value: &str) -> bool {
    Path::new(value).is_absolute()
        && !value.contains(char::is_control)
        && !value.contains("${")
        && !value.contains("://")
}

fn arguments(args: &[&str], command: &str) -> bool {
    matches!(args, [cmd,id,"--data-dir",dir] |
        [cmd,id,"--data-dir",dir,"--harness","claude"|"codex"|"antigravity"]
        if *cmd == command && validate_id(id).is_ok() && path(dir))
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
        .is_some_and(|args| arguments(&args, "run-mcp"))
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
    if !path(exe) || !arguments(args, "mcp-headers") {
        return Err(Error::InvalidDestination);
    }
    Ok(std::iter::once(exe)
        .chain(args.iter().copied())
        .map(quote)
        .collect::<Result<Vec<_>, _>>()?
        .join(" "))
}

pub(crate) fn headers(command: &str) -> bool {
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
    Path::new(exe).file_stem().is_some_and(|s| s == "agenthub")
        && header_command(exe, &args.iter().map(String::as_str).collect::<Vec<_>>())
            .is_ok_and(|s| s == command)
}
