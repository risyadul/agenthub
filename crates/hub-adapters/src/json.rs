//! Shared semantic edits for the two JSON harnesses. Only touched keys
//! are replaced in the ordered document, even when CAS retries.
use crate::Server;
use hub_core::{
    planner,
    state::{Entries, FilePatch},
    Error,
};
use serde::{
    de::{MapAccess, Visitor},
    Deserializer, Serialize,
};
use serde_json::value::RawValue;
use serde_json::{json, ser::PrettyFormatter, Serializer, Value};
use std::collections::HashSet;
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

// Keep the original scalar tokens separate from the planner's Value view.
// Even arbitrary-precision Value normalizes exponent case and signs. Parse
// each object as a sequence so duplicate decoded keys cannot overwrite data.
pub enum Document {
    Object(Vec<(String, Document)>),
    Array(Vec<Document>),
    Scalar(Box<RawValue>),
    Edited(Value),
}

impl Serialize for Document {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Object(fields) => serializer.collect_map(fields.iter().map(|(k, v)| (k, v))),
            Self::Array(items) => items.serialize(serializer),
            Self::Scalar(raw) => raw.serialize(serializer),
            Self::Edited(entry) => entry.serialize(serializer),
        }
    }
}

struct ObjectVisitor(usize);
impl<'de> Visitor<'de> for ObjectVisitor {
    type Value = Document;
    fn expecting(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.write_str("an object with unique members")
    }
    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Document, M::Error> {
        let mut seen = HashSet::new();
        let mut fields = Vec::new();
        while let Some(key) = map.next_key::<String>()? {
            // serde_json interprets these decoded leading keys as internal
            // representations with arbitrary_precision or raw_value enabled.
            if fields.is_empty()
                && matches!(
                    key.as_str(),
                    "$serde_json::private::Number" | "$serde_json::private::RawValue"
                )
            {
                return Err(serde::de::Error::custom("reserved JSON key"));
            }
            if !seen.insert(key.clone()) {
                return Err(serde::de::Error::custom("duplicate JSON key"));
            }
            let raw = map.next_value::<&RawValue>()?;
            let child = parse(raw, self.0 + 1).map_err(serde::de::Error::custom)?;
            fields.push((key, child));
        }
        Ok(Document::Object(fields))
    }
}

fn parse(raw: &RawValue, depth: usize) -> Result<Document, Error> {
    // Nested RawValue deserializers start with their own recursion budget.
    if depth >= 128 {
        return Err(Error::UnsupportedTargetShape);
    }
    let text = raw.get();
    match text.as_bytes()[0] {
        b'{' => serde_json::Deserializer::from_str(text)
            .deserialize_map(ObjectVisitor(depth))
            .map_err(|_| Error::UnsupportedTargetShape),
        b'[' => {
            let items: Vec<&RawValue> =
                serde_json::from_str(text).map_err(|_| Error::UnsupportedTargetShape)?;
            items
                .into_iter()
                .map(|item| parse(item, depth + 1))
                .collect::<Result<_, _>>()
                .map(Document::Array)
        }
        _ => {
            // RawValue validates grammar but permits unpaired surrogate escapes.
            if text.starts_with('"') {
                serde_json::from_str::<String>(text).map_err(|_| Error::UnsupportedTargetShape)?;
            }
            Ok(Document::Scalar(raw.to_owned()))
        }
    }
}

pub fn document(bytes: &[u8], servers_only: bool) -> Result<Document, Error> {
    let raw: &RawValue =
        serde_json::from_slice(bytes).map_err(|_| Error::UnsupportedTargetShape)?;
    let root = parse(raw, 0)?;
    let Document::Object(fields) = &root else {
        return Err(Error::UnsupportedTargetShape);
    };
    for (key, value) in fields {
        if (key == "mcpServers" && !matches!(value, Document::Object(_)))
            || (servers_only && key != "mcpServers")
        {
            return Err(Error::UnsupportedTargetShape);
        }
    }
    Ok(root)
}

pub fn entries(root: &Document) -> Result<Entries, Error> {
    let Document::Object(fields) = root else {
        return Err(Error::UnsupportedTargetShape);
    };
    let Some((_, Document::Object(servers))) = fields.iter().find(|(k, _)| k == "mcpServers")
    else {
        return Ok(Entries::new());
    };
    servers
        .iter()
        .map(|(id, server)| {
            let value = serde_json::to_value(server).map_err(|_| Error::UnsupportedTargetShape)?;
            Ok((id.clone(), value))
        })
        .collect()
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

fn edit_servers(root: &mut Document, patch: &FilePatch, mutable: &[&str]) -> Result<(), Error> {
    let mut after = planner::patched(entries(root)?, patch, mutable)?;
    if patch.edits.is_empty() {
        return Ok(());
    }
    let Document::Object(fields) = root else {
        return Err(Error::UnsupportedTargetShape);
    };
    if !fields.iter().any(|(k, _)| k == "mcpServers") {
        fields.push(("mcpServers".into(), Document::Object(Vec::new())));
    }
    let Some((_, Document::Object(servers))) = fields.iter_mut().find(|(k, _)| k == "mcpServers")
    else {
        return Err(Error::UnsupportedTargetShape);
    };
    // Replacements retain their positions. Append only newly managed keys.
    servers.retain_mut(|(key, entry)| {
        if !patch.edits.contains_key(key) {
            return true;
        }
        if let Some(value) = after.remove(key) {
            *entry = Document::Edited(value);
            true
        } else {
            false
        }
    });
    for key in patch.edits.keys() {
        if let Some(value) = after.remove(key) {
            servers.push((key.clone(), Document::Edited(value)));
        }
    }
    Ok(())
}

pub fn render_patch(
    mut root: Document,
    raw: Option<&[u8]>,
    patch: &FilePatch,
    mutable: &[&str],
) -> Result<Vec<u8>, Error> {
    // Import only takes over existing keys. Splice the validated value
    // spans so even escape spelling and whitespace of unmanaged neighbors
    // survive. Recompute against every fresh CAS snapshot.
    if let Some(raw) = raw.filter(|_| {
        !patch.edits.is_empty()
            && patch
                .edits
                .values()
                .all(|e| e.previous.is_some() && e.new.is_some())
    }) {
        let after = planner::patched(entries(&root)?, patch, mutable)?;
        return replace_values(raw, patch, &after);
    }
    edit_servers(&mut root, patch, mutable)?;
    let mut bytes = vec![];
    let formatter = PrettyFormatter::with_indent(indent(raw.unwrap_or_default()));
    root.serialize(&mut Serializer::with_formatter(&mut bytes, formatter))
        .map_err(|_| Error::UnsupportedTargetShape)?;
    if raw.is_none_or(|s| s.ends_with(b"\n")) {
        bytes.push(b'\n');
    }
    // Removing a server can promote a reserved marker to first position.
    document(&bytes, false)?;
    Ok(bytes)
}

fn replace_values(raw: &[u8], patch: &FilePatch, after: &Entries) -> Result<Vec<u8>, Error> {
    use std::collections::BTreeMap;
    type Object<'a> = BTreeMap<String, &'a RawValue>;
    let root: Object = serde_json::from_slice(raw).map_err(|_| Error::UnsupportedTargetShape)?;
    let servers: Object =
        serde_json::from_str(root.get("mcpServers").ok_or(Error::ConcurrentWrite)?.get())
            .map_err(|_| Error::UnsupportedTargetShape)?;
    let mut spans = vec![];
    for (key, edit) in &patch.edits {
        // A change of ownership or runtime can leave the native entry
        // identical. The live preimage has already passed planner::patched.
        // Keep its exact tokens and still verify the complete result below.
        if edit.previous == edit.new {
            continue;
        }
        let body = servers.get(key).ok_or(Error::ConcurrentWrite)?.get();
        let offset = body.as_ptr() as usize - raw.as_ptr() as usize;
        spans.push((offset, offset + body.len(), key));
    }
    spans.sort_unstable();
    let mut out = Vec::new();
    let mut start = 0;
    for (begin, end, key) in spans {
        out.extend_from_slice(&raw[start..begin]);
        serde_json::to_writer(&mut out, &after[key]).map_err(|_| Error::InvalidServer)?;
        start = end;
    }
    out.extend_from_slice(&raw[start..]);
    if entries(&document(&out, false)?)? != *after {
        return Err(Error::VerificationFailed);
    }
    Ok(out)
}
