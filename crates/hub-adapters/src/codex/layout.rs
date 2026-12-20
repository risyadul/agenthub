//! Most edits are already byte-reversible. For the others, describe just
//! the replaced spans using the safe semantic values already in the journal.
//! Never save TOML snippets. Comments are copied from the live replacement.
use super::{document, entries, patch};
use hub_core::{
    state::{CodexLayout, Entries, FilePatch, LayoutEdit, LayoutPiece, LayoutPosition},
    Error,
};
use serde_json::Value;
use toml_edit::Document;

// This order is part of the journal format. Rebuild from the prior values
// on sync and the inverse's desired values on rollback. The mutable toggle
// may disappear independently, so its vocabulary must always be present.
fn vocabulary(file: &FilePatch, prior: &Entries) -> Result<Vec<String>, Error> {
    let mut words: Vec<String> = [
        "mcp_servers",
        "enabled",
        "true",
        "false",
        " ",
        "\t",
        "\n",
        "\r",
        "[",
        "]",
        "=",
        ".",
        ",",
        "{",
        "}",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    for id in file.edits.keys() {
        words.push(id.clone());
        let Some(entry) = prior.get(id) else { continue };
        for (key, value) in entry.as_object().ok_or(Error::UnsupportedTargetShape)? {
            if key == "enabled" {
                continue;
            }
            words.push(key.clone());
            let values = value
                .as_array()
                .map_or(std::slice::from_ref(value), Vec::as_slice);
            for v in values {
                words.push(patch::encode(v)?.to_string());
                if let Value::String(s) = v {
                    if !s.contains('\'') {
                        words.push(format!("'{s}'"));
                    }
                }
            }
        }
    }
    words.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
    words.dedup();
    Ok(words)
}

fn describe(
    mut original: &str,
    written: &str,
    words: &[String],
) -> Result<Vec<LayoutPiece>, Error> {
    let mut pieces = vec![];
    let mut copied = 0;
    while !original.is_empty() {
        if original.starts_with('#') {
            let comment = original.split(['\r', '\n']).next().unwrap();
            let start = copied
                + written[copied..]
                    .find(comment)
                    .ok_or(Error::UnsupportedTargetShape)?;
            copied = start + comment.len();
            pieces.push(LayoutPiece::Comment(start..copied));
            original = &original[comment.len()..];
        } else {
            let (index, word) = words
                .iter()
                .enumerate()
                .find(|(_, word)| !word.is_empty() && original.starts_with(word.as_str()))
                .ok_or(Error::UnsupportedTargetShape)?;
            pieces.push(LayoutPiece::Token(index));
            original = &original[word.len()..];
        }
    }
    Ok(pieces)
}

// Resolve changed values through their live CST instead of byte offsets.
// This tolerates new lines, removed toggles and edits to sibling tables.
fn location(
    post: &Document<&str>,
    file: &FilePatch,
    words: &[String],
    pos: usize,
    len: usize,
) -> LayoutPosition {
    let text = post.raw();
    if len > 0 && pos + len == text.len() && text[pos..].trim_start().starts_with("[mcp_servers.") {
        return LayoutPosition::Tail;
    }
    for (server, id) in file.edits.keys().enumerate() {
        if let Some(table) = post
            .get("mcp_servers")
            .and_then(|s| s.get(id))
            .and_then(|v| v.as_table())
        {
            for (name, field) in table.iter() {
                if field.span() == Some(pos..pos + len) {
                    if let Some(key) = words.iter().position(|w| w == name) {
                        return LayoutPosition::Field { server, key };
                    }
                }
            }
        }
    }
    let prefix = &text[..pos];
    LayoutPosition::Line {
        line: prefix.matches('\n').count(),
        column: prefix.rsplit('\n').next().unwrap().len(),
    }
}

pub(super) fn capture(
    doc: &Document<&str>,
    file: &FilePatch,
    changes: &patch::Changes,
    rendered: &str,
) -> Result<CodexLayout, Error> {
    let prior = entries(doc)?;
    let post = document(Some(rendered.as_bytes()))?;
    let inverse = patch::changes(&post, file, &prior)?;
    let mut layout = CodexLayout::default();
    if patch::apply(rendered, &inverse)? == doc.raw() {
        return Ok(layout);
    }
    let words = vocabulary(file, &prior)?;
    let mut cursor = 0;
    let mut pos = 0;
    for (span, written) in changes {
        pos += span.start - cursor;
        layout.edits.push(LayoutEdit {
            position: location(&post, file, &words, pos, written.len()),
            written: written.len(),
            original: describe(&doc.raw()[span.clone()], written, &words)?,
        });
        cursor = span.end;
        pos += written.len();
    }
    if restore(rendered, file, &prior, &layout)? != doc.raw() {
        return Err(Error::UnsupportedTargetShape);
    }
    Ok(layout)
}

pub(super) fn restore(
    text: &str,
    file: &FilePatch,
    prior: &Entries,
    layout: &CodexLayout,
) -> Result<String, Error> {
    let words = vocabulary(file, prior)?;
    let doc = document(Some(text.as_bytes()))?;
    let mut lines = vec![0];
    lines.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    let mut changes = vec![];
    for edit in &layout.edits {
        let start = match edit.position {
            LayoutPosition::Field { server, key } => {
                let id = file
                    .edits
                    .keys()
                    .nth(server)
                    .ok_or(Error::StaleTransaction)?;
                let key = words.get(key).ok_or(Error::StaleTransaction)?;
                doc.get("mcp_servers")
                    .and_then(|s| s.get(id))
                    .and_then(|s| s.get(key))
                    .and_then(|v| v.span())
                    .map(|s| s.start)
            }
            LayoutPosition::Line { line, column } => {
                lines.get(line).and_then(|i| i.checked_add(column))
            }
            LayoutPosition::Tail => text.len().checked_sub(edit.written),
        }
        .ok_or(Error::StaleTransaction)?;
        let end = start
            .checked_add(edit.written)
            .ok_or(Error::StaleTransaction)?;
        let written = text.get(start..end).ok_or(Error::StaleTransaction)?;
        let mut original = String::new();
        for piece in &edit.original {
            let word = match piece {
                LayoutPiece::Token(i) => words.get(*i).map(String::as_str),
                LayoutPiece::Comment(range) => written
                    .get(range.clone())
                    .filter(|c| c.starts_with('#') && !c.contains(['\r', '\n'])),
            }
            .ok_or(Error::StaleTransaction)?;
            original.push_str(word);
        }
        changes.push((start..end, original));
    }
    let restored = patch::apply(text, &changes)?;
    // Positions alone never authorize a write. A sibling change or a
    // shifted boundary must survive a byte-for-byte forward replay.
    let candidate = document(Some(restored.as_bytes()))?;
    let live = entries(&doc)?;
    let redo = patch::changes(&candidate, file, &live)?;
    if patch::apply(&restored, &redo)? != text {
        return Err(Error::StaleTransaction);
    }
    Ok(restored)
}
