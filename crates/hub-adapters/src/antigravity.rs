use crate::{json, AdapterCapabilities, HarnessAdapter, HarnessId, ReloadRequirement, Server};
use hub_core::{
    state::{Entries, FilePatch},
    Error, HostPaths,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub struct AntigravityAdapter;

const STRICT_JSON: crate::Version = (1, 5, 32);
const SKIP: &str = "SKIPPED_NO_HEADERS_HELPER — Antigravity has no dynamic headersHelper. Skipped to avoid plaintext secrets in mcp_config.json and .bak files.";

// Replace comments with whitespace so invalid tokens separated by a comment
// cannot turn into a valid number or literal. Leave escapes and URLs intact.
fn strip_comments(bytes: &mut [u8]) -> Result<bool, Error> {
    let mut changed = false;
    let mut quoted = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => quoted = !quoted,
            b'\\' if quoted => i += 1,
            b'/' if !quoted => {
                let start = i;
                match bytes.get(i + 1) {
                    Some(b'/') => {
                        i += 2;
                        while i < bytes.len() && !matches!(bytes[i], b'\r' | b'\n') {
                            i += 1;
                        }
                    }
                    Some(b'*') => {
                        i += 2;
                        let end = bytes[i..]
                            .windows(2)
                            .position(|p| p == b"*/")
                            .ok_or(Error::UnsupportedTargetShape)?;
                        i += end + 2;
                    }
                    _ => return Err(Error::UnsupportedTargetShape),
                }
                bytes[start..i].fill(b' ');
                changed = true;
                continue;
            }
            _ => (),
        }
        i += 1;
    }
    Ok(changed)
}

fn document(raw: Option<&[u8]>) -> Result<(json::Document, bool), Error> {
    let mut bytes = raw.unwrap_or(b"{}").to_vec();
    let comments = strip_comments(&mut bytes)?;
    Ok((json::document(&bytes, true)?, comments))
}

impl HarnessAdapter for AntigravityAdapter {
    fn skill_directory(&self) -> &'static str {
        ".gemini/config/skills"
    }
    fn skill_policy(
        &self,
        skill: &hub_core::planner::skills::Skill,
        fields: &mut std::collections::BTreeSet<hub_core::skills::policies::Field>,
        notices: &mut Vec<String>,
    ) {
        use hub_core::skills::policies::Field;
        if skill.hide_from_menu {
            fields.insert(Field::DisableSlashCommand);
        }
        if skill.manual_only {
            notices.push("manual_only is unsupported on Antigravity. Exclude Antigravity if autonomous use is unsafe.".into());
        }
    }
    fn id(&self) -> HarnessId {
        HarnessId::Antigravity
    }
    fn binary(&self) -> &'static str {
        "agy"
    }
    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            min_versions: &[
                ("command", STRICT_JSON),
                ("serverUrl", STRICT_JSON),
                ("skills.json", STRICT_JSON),
                (".agents/skills", (1, 5, 16)),
            ],
            app_mutable_subfields: &["disabled"],
            reload_requirement: ReloadRequirement::RestartPanel,
        }
    }
    fn canonical_target_path(&self, paths: &HostPaths) -> Result<PathBuf, Error> {
        paths.harness_destination(&paths.home()?.join(".gemini/config/mcp_config.json"))
    }
    fn validate_links(&self, paths: &HostPaths, target: &Path) -> Result<(), Error> {
        // On migrated installs both names must resolve to the same file.
        // A dangling migration link is harmless before the first sync.
        let legacy = paths.home()?.join(".gemini/antigravity/mcp_config.json");
        if legacy.is_symlink()
            && legacy.try_exists()?
            && paths.harness_destination(&legacy)? != target
        {
            return Err(Error::PathChanged);
        }
        Ok(())
    }
    fn read_entries(&self, raw: Option<&[u8]>) -> Result<Entries, Error> {
        json::entries(&document(raw)?.0)
    }
    fn read_target(&self, raw: Option<&[u8]>) -> Result<crate::TargetRead, Error> {
        let (root, comments) = document(raw)?;
        Ok(crate::TargetRead {
            entries: json::entries(&root)?,
            profiles: Default::default(),
            rewrite_notice: comments.then_some(
                "Antigravity — Legacy JSONC comments will be removed on write. agy 1.5.32+ requires strict JSON.",
            ),
        })
    }
    fn skip_reason(&self, server: &Server<'_>) -> Option<&'static str> {
        (server.is_http()
            && server
                .get("secret_headers")
                .and_then(|item| item.as_table_like())
                .is_some_and(|map| !map.is_empty()))
        .then_some(SKIP)
    }
    fn render_entry(&self, server: &Server<'_>) -> Result<Value, Error> {
        if self.skip_reason(server).is_some() {
            return Err(Error::InvalidServer);
        }
        let http = server.is_http();
        let mut value = if http {
            // The URL alone delegates OAuth to Antigravity.
            json!({"serverUrl":server.http_url()?})
        } else {
            json::stdio(server)?
        };
        json::add_maps(&mut value, server);
        if let Some(seconds) = server.timeout_seconds() {
            value["timeoutSeconds"] = seconds
                .as_integer()
                .filter(|&n| n > 0 || n == -1)
                .ok_or(Error::InvalidServer)?
                .into();
        } else if http {
            // Antigravity defaults to a 180-second call timeout.
            value["timeoutSeconds"] = 180.into();
        }
        Ok(value)
    }
    fn render_patch(&self, raw: Option<&[u8]>, patch: &FilePatch) -> Result<Vec<u8>, Error> {
        let mut strict = raw.map(<[u8]>::to_vec);
        if let Some(bytes) = &mut strict {
            strip_comments(bytes)?;
        }
        json::render_patch(
            document(raw)?.0,
            strict.as_deref(),
            patch,
            self.capabilities().app_mutable_subfields,
        )
    }
}

// Validate the entire strict JSON document (including duplicate keys), then
// splice only the exclude value. Preserve every other token verbatim.
pub(crate) fn exclusions(
    raw: Option<&[u8]>,
    old: &hub_core::skills::State,
    next: &mut hub_core::skills::State,
) -> Result<Option<Vec<u8>>, Error> {
    exclusions_with_undo(raw, old, next, &mut Default::default())
}

pub(crate) fn exclusions_with_undo(
    raw: Option<&[u8]>,
    old: &hub_core::skills::State,
    next: &mut hub_core::skills::State,
    undo: &mut hub_core::skills::ManifestUndo,
) -> Result<Option<Vec<u8>>, Error> {
    use serde_json::value::RawValue;
    use std::collections::BTreeMap;
    let bytes = raw.unwrap_or(b"{}");
    json::document(bytes, false)?;
    let fields: BTreeMap<String, &RawValue> =
        serde_json::from_slice(bytes).map_err(|_| Error::UnsupportedTargetShape)?;
    let exclude = fields.get("exclude");
    let values: Vec<&RawValue> = exclude
        .map_or(Ok(Vec::new()), |v| serde_json::from_str(v.get()))
        .map_err(|_| Error::UnsupportedTargetShape)?;
    let mut remaining = old.tracked_antigravity_excludes.clone();
    let requested = next.tracked_antigravity_excludes.clone();
    let mut ranges = vec![];
    let mut kept = 0;
    let mut added = vec![];
    let original = exclude.map_or("[]", |v| v.get());
    let mut array = original.to_owned();
    for token in values {
        let name: String =
            serde_json::from_str(token.get()).map_err(|_| Error::UnsupportedTargetShape)?;
        if !remaining.remove(&name) {
            if old.tracked_antigravity_excludes.contains(&name) {
                return Err(Error::SkillConflict);
            }
            next.tracked_antigravity_excludes.remove(&name);
            kept += 1;
        } else if requested.contains(&name) {
            kept += 1;
        } else {
            let start = token.get().as_ptr() as usize - original.as_ptr() as usize;
            ranges.push(start..start + token.get().len());
        }
    }
    if !remaining.is_empty() {
        return Err(Error::SkillConflict);
    }
    for name in next
        .tracked_antigravity_excludes
        .difference(&old.tracked_antigravity_excludes)
    {
        hub_core::skills::validate_name(name)?;
        added.push(name);
    }
    let active = !next.tracked_antigravity_excludes.is_empty();
    next.created_gemini_file =
        active && (next.created_gemini_file || raw.is_none() || old.created_gemini_file);
    next.created_exclude =
        active && (next.created_exclude || exclude.is_none() || old.created_exclude);
    if !active {
        next.gemini_config = None
    }
    if next.tracked_antigravity_excludes == old.tracked_antigravity_excludes {
        next.gemini_slots.clone_from(&old.gemini_slots);
        return Ok(raw.map(Vec::from));
    }
    // Work backwards so offsets into the borrowed raw array remain valid.
    let base = original.as_ptr() as usize;
    for span in ranges.into_iter().rev() {
        let prefix = array[..span.start].trim_end();
        let removed = if prefix.ends_with(',') {
            prefix.len() - 1..span.end
        } else {
            let tail = array[span.end..].trim_start();
            let end = if tail.starts_with(',') {
                array.len() - tail.len() + 1
            } else {
                span.end
            };
            span.start..end
        };
        // The span contains one verified owned JSON string, a comma if
        // present, and only the intervening JSON whitespace.
        undo.insertions.push((
            base - bytes.as_ptr() as usize + removed.start,
            array[removed.clone()].to_owned(),
        ));
        array.replace_range(removed, "");
    }
    // An ordinal of zero owns the following comma. Later tokens own
    // the preceding comma. Keep the unmanaged whitespace on its original side.
    added.sort_by_key(|name| next.gemini_slots.get(*name).copied().unwrap_or(usize::MAX));
    for name in added {
        let slot = next
            .gemini_slots
            .get(name)
            .copied()
            .unwrap_or(kept)
            .min(kept);
        let value = format!("\"{name}\"");
        let start;
        let initial = array.len();
        if slot < kept {
            let tokens: Vec<&RawValue> =
                serde_json::from_str(&array).map_err(|_| Error::UnsupportedTargetShape)?;
            let at = tokens[slot].get().as_ptr() as usize - array.as_ptr() as usize;
            start = at;
            array.insert_str(at, &format!("{value},"));
        } else {
            start = initial - 1;
            if kept != 0 {
                array.insert(array.len() - 1, ',');
            }
            array.insert_str(array.len() - 1, &value);
        }
        if exclude.is_some() {
            undo.deletions.push((
                base - bytes.as_ptr() as usize + start,
                array.len() - initial,
            ));
        }
        kept += 1;
    }
    if active && next.gemini_slots.is_empty() {
        let names: Vec<String> =
            serde_json::from_str(&array).map_err(|_| Error::UnsupportedTargetShape)?;
        for (index, name) in names.into_iter().enumerate() {
            if next.tracked_antigravity_excludes.contains(&name) {
                next.gemini_slots.insert(name, index);
            }
        }
    }
    let mut text = std::str::from_utf8(bytes)
        .map_err(|_| Error::UnsupportedTargetShape)?
        .to_owned();
    if let Some(v) = exclude {
        let start = v.get().as_ptr() as usize - bytes.as_ptr() as usize;
        let end = start + v.get().len();
        if old.created_exclude && kept == 0 && text[..start].ends_with("\"exclude\":") {
            // The array now holds no unmanaged tokens. Record the empty
            // field and the delimiter from whichever side supplied it.
            text.replace_range(start..end, &array);
            let end = start + array.len();
            let key = start - "\"exclude\":".len();
            let prefix = text[..key].trim_end();
            let tail = text[end..].trim_start();
            let span = if prefix.ends_with(',') {
                prefix.len() - 1..end
            } else if tail.starts_with(',') {
                key..text.len() - tail.len() + 1
            } else {
                key..end
            };
            undo.insertions
                .push((span.start, text[span.clone()].to_owned()));
            text.replace_range(span, "");
        } else {
            text.replace_range(start..end, &array)
        }
    } else {
        let at = text.rfind('}').ok_or(Error::UnsupportedTargetShape)?;
        let separator = if fields.is_empty() { "" } else { "," };
        let field = format!("{separator}\"exclude\":{array}");
        undo.deletions.push((at, field.len()));
        text.insert_str(at, &field);
    }
    json::document(text.as_bytes(), false)?;
    Ok(if old.created_gemini_file && text == "{}" {
        None
    } else {
        Some(text.into_bytes())
    })
}
