//! Shared semantic edits for the two JSON harnesses. Only touched keys
//! are replaced in the ordered document, even when CAS retries.
use crate::Server;
use hub_core::{
    planner,
    state::{Entries, FilePatch},
    Error,
};
use serde::Serialize;
use serde_json::{json, ser::PrettyFormatter, Serializer, Value};
use toml_edit::Item;

fn indent(bytes: &[u8]) -> &[u8] {
    for line in bytes.split(|b| *b == b'\n') {
        let n = line
            .iter()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count();
        if n > 0 && line.get(n) == Some(&b'"') {
            return &line[..n];
        }
    }
    b"  "
}

pub fn entries(mut root: Value) -> Result<Entries, Error> {
    match root.get_mut("mcpServers") {
        None => Ok(Entries::new()),
        Some(v) => serde_json::from_value(v.take()).map_err(|_| Error::UnsupportedTargetShape),
    }
}

pub fn stdio(server: &Server<'_>) -> Result<Value, Error> {
    let mut entry = json!({"command":server.required("command")?});
    if let Some(args) = server
        .get("args")
        .and_then(Item::as_array)
        .filter(|a| !a.is_empty())
    {
        entry["args"] = json!(args.iter().map(|v| v.as_str()).collect::<Vec<_>>());
    }
    if let Some(cwd) = server
        .get("cwd")
        .and_then(Item::as_str)
        .filter(|s| !s.is_empty())
    {
        entry["cwd"] = cwd.into();
    }
    Ok(entry)
}

// Keep unsafe desired values for redacted previews only. The planner
// and journal refuse to commit them.
pub fn add_maps(value: &mut Value, server: &Server<'_>) {
    for field in [
        "env",
        "headers",
        "http_headers",
        "secret_env",
        "secret_headers",
    ] {
        if let Some(map) = server
            .get(field)
            .and_then(Item::as_table_like)
            .filter(|t| !t.is_empty())
        {
            value[field] = Value::Object(
                map.iter()
                    .map(|(k, v)| (k.into(), json!(v.as_str())))
                    .collect(),
            );
        }
    }
}

pub fn render_patch(
    mut root: Value,
    raw: Option<&[u8]>,
    patch: &FilePatch,
    mutable: &[&str],
) -> Result<Vec<u8>, Error> {
    let after = planner::patched(entries(root.clone())?, patch, mutable)?;
    let servers = root
        .as_object_mut()
        .unwrap()
        .entry("mcpServers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .unwrap();
    for key in patch.edits.keys() {
        match after.get(key) {
            Some(entry) => {
                servers.insert(key.clone(), entry.clone());
            }
            None => {
                servers.shift_remove(key);
            }
        }
    }
    let mut bytes = vec![];
    let formatter = PrettyFormatter::with_indent(indent(raw.unwrap_or_default()));
    root.serialize(&mut Serializer::with_formatter(&mut bytes, formatter))
        .map_err(|_| Error::UnsupportedTargetShape)?;
    if raw.is_none_or(|s| s.ends_with(b"\n")) {
        bytes.push(b'\n');
    }
    Ok(bytes)
}
