//! Use toml_edit's CST spans so even mixed newlines, dotted keys and
//! whitespace elsewhere in the document stay byte-for-byte identical.
use super::{field_value, table};
use hub_core::{
    state::{Entries, FilePatch},
    Error,
};
use serde_json::Value;
use std::ops::Range;
use toml_edit::{Array, Document, InlineTable, Item, Key, Value as Toml};

pub(super) fn encode(value: &Value) -> Result<Toml, Error> {
    Ok(match value {
        Value::String(s) => Toml::from(s.as_str()),
        Value::Bool(b) => Toml::from(*b),
        Value::Number(n) if n.is_i64() => Toml::from(n.as_i64().unwrap()),
        Value::Number(n) if n.is_f64() => Toml::from(n.as_f64().unwrap()),
        Value::Array(items) => Toml::Array(items.iter().map(encode).collect::<Result<Array, _>>()?),
        Value::Object(map) => {
            let mut inline = InlineTable::new();
            for (k, v) in map {
                inline.insert(k, encode(v)?);
            }
            Toml::InlineTable(inline)
        }
        _ => return Err(Error::UnsupportedTargetShape),
    })
}

pub(super) type Changes = Vec<(Range<usize>, String)>;

pub(super) fn line_end(text: &str, pos: usize) -> usize {
    text[pos..].find('\n').map_or(text.len(), |i| pos + i + 1)
}

// Remove syntax only. An inline comment becomes a standalone comment.
fn remove(text: &str, span: Range<usize>, changes: &mut Changes) {
    let start = text[..span.start].rfind('\n').map_or(0, |i| i + 1);
    let end = line_end(text, span.end);
    if text[span.end..end].contains('#') {
        changes.push((start..span.end, String::new()));
    } else {
        changes.push((start..end, String::new()));
    }
}

// Between array values only a separator, whitespace and comments are legal.
// A comma inside a comment is data, even before the first element.
fn without_separator(gap: &str) -> String {
    let mut out = String::new();
    for line in gap.split_inclusive('\n') {
        let syntax = line.split_once('#').map_or(line, |(syntax, _)| syntax);
        out.push_str(&syntax.replace(',', ""));
        out.push_str(&line[syntax.len()..]);
    }
    out
}

// Keep the separators, comments and whitespace of an edited argv array.
// Spans distinguish real comments from '#' inside quoted arguments.
fn argv(text: &str, array: &Array, next: &[Value]) -> Result<String, Error> {
    let span = array.span().ok_or(Error::UnsupportedTargetShape)?;
    let mut cursor = span.start + 1;
    let mut out = String::from("[");
    for (index, old) in array.iter().enumerate() {
        let range = old.span().ok_or(Error::UnsupportedTargetShape)?;
        let gap = &text[cursor..range.start];
        if index >= next.len() {
            out.push_str(&without_separator(gap));
        } else {
            out.push_str(gap);
            if old.as_str() == next[index].as_str() {
                out.push_str(&text[range.clone()]);
            } else {
                out.push_str(&encode(&next[index])?.to_string());
            }
        }
        cursor = range.end;
    }
    for (i, v) in next.iter().enumerate().skip(array.len()) {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&encode(v)?.to_string());
    }
    let tail = &text[cursor..span.end];
    if next.is_empty() && array.trailing_comma() {
        out.push_str(&without_separator(tail));
    } else {
        out.push_str(tail);
    }
    Ok(out)
}

fn update_inline(
    text: &str,
    inline: &mut Toml,
    fields: &dyn toml_edit::TableLike,
    next: &serde_json::Map<String, Value>,
) -> Result<(), Error> {
    let t = inline
        .as_inline_table_mut()
        .ok_or(Error::UnsupportedTargetShape)?;
    // There is no place for a standalone comment inside a TOML 1.0
    // inline table. Do not silently erase a commented multiline array.
    for (key, field) in fields.iter().filter(|(k, _)| !next.contains_key(*k)) {
        if key != "tools"
            && field
                .as_array()
                .is_some_and(|a| argv(text, a, &[]).is_ok_and(|v| v.contains('#')))
        {
            return Err(Error::UnsupportedTargetShape);
        }
    }
    t.retain(|k, _| k == "tools" || next.contains_key(k));
    for (key, value) in next {
        if fields
            .get(key)
            .is_some_and(|old| field_value(old) == *value)
        {
            continue;
        }
        let mut new = match (fields.get(key).and_then(Item::as_array), value.as_array()) {
            (Some(array), Some(args)) => argv(text, array, args)?
                .parse::<Toml>()
                .map_err(|_| Error::UnsupportedTargetShape)?,
            _ => encode(value)?,
        };
        if let Some(old) = t.get_mut(key) {
            *new.decor_mut() = old.decor().clone();
            *old = new;
        } else {
            t.insert(key, new);
        }
    }
    Ok(())
}

pub(super) fn changes(
    doc: &Document<&str>,
    patch: &FilePatch,
    after: &Entries,
) -> Result<Changes, Error> {
    changes_at(doc, patch, after, doc.raw().len())
}

// Forward replay inserts at the original boundary, before any newer suffix.
pub(super) fn changes_at(
    doc: &Document<&str>,
    patch: &FilePatch,
    after: &Entries,
    append_at: usize,
) -> Result<Changes, Error> {
    let text = doc.raw();
    let prefix = text.get(..append_at).ok_or(Error::StaleTransaction)?;
    let newline = if prefix.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut changes = Changes::new();
    let mut append = String::new();
    let servers = doc.get("mcp_servers");
    for id in patch.edits.keys() {
        let next = after
            .get(id)
            .map(|v| v.as_object().ok_or(Error::UnsupportedTargetShape))
            .transpose()?;
        let current = servers.and_then(|s| s.get(id));
        let Some(current) = current else {
            if let Some(fields) = next {
                append.push_str(&format!("[mcp_servers.{}]{newline}", Key::new(id)));
                for (key, value) in fields {
                    append.push_str(&format!("{} = {}{newline}", Key::new(key), encode(value)?));
                }
            }
            continue;
        };
        let fields = table(current)?;
        // A tools-only server is invalid Codex TOML. Refuse a destructive
        // removal if it would also have to remove the user's tool policies.
        if next.is_none() && fields.contains_key("tools") {
            return Err(Error::UnsupportedTargetShape);
        }
        let header = current.span().ok_or(Error::UnsupportedTargetShape)?;
        // A value-only edit uses the same individual CST spans for inline
        // and ordinary tables. In particular, the inverse must not span
        // an adjacent enabled field which Codex can change or remove.
        let same_keys = next.is_some_and(|next| {
            next.keys().all(|key| fields.contains_key(key))
                && fields
                    .iter()
                    .all(|(key, _)| key == "tools" || next.contains_key(key))
        });
        if current.is_inline_table() && !same_keys {
            if let Some(next) = next {
                let mut inline = text[header.clone()]
                    .parse::<Toml>()
                    .map_err(|_| Error::UnsupportedTargetShape)?;
                update_inline(text, &mut inline, fields, next)?;
                changes.push((header, inline.to_string()));
            } else {
                // A multiline array can carry comments anywhere inside an
                // inline child. A whole-child delete has no safe anchor
                // for them. Refuse conservatively, including quoted '#'.
                if text[header.clone()].contains('#') {
                    return Err(Error::UnsupportedTargetShape);
                }
                remove(text, header, &mut changes);
            }
            continue;
        }
        for (key, old) in fields.iter().filter(|(k, _)| *k != "tools") {
            let span = old.span().ok_or(Error::UnsupportedTargetShape)?;
            let new = next.and_then(|n| n.get(key));
            if new.is_some_and(|v| field_value(old) == *v) {
                continue;
            }
            if !old.is_value() {
                // A takeover may replace a native credential subtable with
                // a helper. During inverse preparation, mask its leaf spans
                // in situ so the layout vocabulary only sees placeholders.
                let map = table(old)?;
                let replay = patch.codex_layout.as_ref().is_some_and(|l| l.restoring)
                    && map.iter().all(|(_, item)| {
                        item.as_str() == Some(hub_core::state::applied_snapshot::PLACEHOLDER)
                    });
                if !matches!(key, "env" | "headers" | "http_headers")
                    || (!replay && patch.edits[id].secret_refs.is_empty())
                {
                    return Err(Error::UnsupportedTargetShape);
                }
                for (name, field) in map.iter() {
                    if !field.is_str() {
                        return Err(Error::UnsupportedTargetShape);
                    }
                    let range = field.span().ok_or(Error::UnsupportedTargetShape)?;
                    if let Some(next) = new {
                        let replacement = next.get(name).ok_or(Error::UnsupportedTargetShape)?;
                        changes.push((range, encode(replacement)?.to_string()));
                    } else {
                        remove(text, range, &mut changes);
                    }
                }
                if new.is_none() && !map.is_dotted() {
                    remove(text, span, &mut changes);
                }
                continue;
            }
            if let Some(array) = old.as_array() {
                let args = new.and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
                let updated = argv(text, array, args)?;
                if new.is_some() {
                    changes.push((span, updated));
                    continue;
                }
                // Preserve any comments inside a removed multiline array.
                let comments = &updated[1..updated.len() - 1];
                if comments.contains('#') {
                    let start = text[..span.start].rfind('\n').map_or(0, |i| i + 1);
                    changes.push((start..span.end, comments.into()));
                    continue;
                }
            }
            if let Some(value) = new {
                changes.push((span, encode(value)?.to_string()));
            } else {
                remove(text, span, &mut changes);
            }
        }
        if let Some(next) = next {
            let mut add = String::new();
            for (key, value) in next.iter().filter(|(k, _)| !fields.contains_key(k)) {
                add.push_str(&format!("{} = {}{newline}", Key::new(key), encode(value)?));
            }
            if !add.is_empty() {
                if fields.is_dotted() {
                    return Err(Error::UnsupportedTargetShape);
                }
                let pos = line_end(text, header.end);
                if !text[..pos].ends_with('\n') {
                    add.insert_str(0, newline);
                }
                changes.push((pos..pos, add));
            }
        } else if !fields.is_dotted() {
            remove(text, header, &mut changes);
        }
    }
    if !append.is_empty() {
        if !prefix.is_empty() && !prefix.ends_with('\n') {
            append.insert_str(0, newline);
        }
        changes.push((append_at..append_at, append));
    }
    changes.sort_by_key(|(span, _)| (span.start, span.end));
    changes.retain(|(span, value)| text[span.clone()] != *value);
    Ok(changes)
}

pub(super) fn apply(text: &str, changes: &Changes) -> Result<String, Error> {
    let mut output = String::new();
    let mut cursor = 0;
    for (span, replacement) in changes {
        output.push_str(
            text.get(cursor..span.start)
                .ok_or(Error::UnsupportedTargetShape)?,
        );
        output.push_str(replacement);
        cursor = span.end;
    }
    output.push_str(&text[cursor..]);
    Ok(output)
}
