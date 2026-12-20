use crate::{
    AdapterCapabilities, HarnessAdapter, HarnessId, ProfileKeys, ReloadRequirement, Server,
};
use hub_core::{
    planner, redact,
    state::{applied_snapshot::PLACEHOLDER, CodexLayout, Entries, FilePatch, Ownership},
    Error, HostPaths,
};
use serde_json::{json, Value};
use std::{fs, io, path::PathBuf};
use toml_edit::{Document, Item, TableLike, Value as Toml};

mod layout;
mod patch;

pub struct CodexAdapter;

/// Serialize an already redacted MCP projection without copying comments or
/// decorations from the original TOML document.
pub fn preview_toml(preview: &Value) -> Result<String, Error> {
    let mut doc = toml_edit::DocumentMut::new();
    let mut servers = toml_edit::Table::new();
    servers.set_implicit(true);
    for (id, entry) in preview["mcpServers"]
        .as_object()
        .ok_or(Error::InvalidState)?
    {
        let mut table = toml_edit::Table::new();
        for (field, value) in entry.as_object().ok_or(Error::InvalidState)? {
            table.insert(field, Item::Value(patch::encode(value)?));
        }
        servers.insert(id, Item::Table(table));
    }
    doc.insert("mcp_servers", Item::Table(servers));
    Ok(doc.to_string())
}

fn document(raw: Option<&[u8]>) -> Result<Document<&str>, Error> {
    let text =
        std::str::from_utf8(raw.unwrap_or_default()).map_err(|_| Error::UnsupportedTargetShape)?;
    Document::parse(text).map_err(|_| Error::UnsupportedTargetShape)
}

fn table(item: &Item) -> Result<&dyn TableLike, Error> {
    item.as_table_like().ok_or(Error::UnsupportedTargetShape)
}

// Keep unknown fields visible to the journal safety check. Only tools are
// outside the managed projection, so tool approvals never enter a backup.
fn entries(doc: &Document<&str>) -> Result<Entries, Error> {
    let mut entries = Entries::new();
    if let Some(servers) = doc.get("mcp_servers") {
        for (id, item) in servers
            .as_table()
            .ok_or(Error::UnsupportedTargetShape)?
            .iter()
        {
            let mut entry = json!({});
            for (key, field) in table(item)?.iter() {
                if key != "tools" {
                    entry[key] = field_value(field);
                }
            }
            entries.insert(id.into(), entry);
        }
    }
    Ok(entries)
}

fn field_value(item: &Item) -> Value {
    if let Some(map) = item.as_table_like() {
        return Value::Object(
            map.iter()
                .map(|(k, v)| (k.into(), json!(v.as_str())))
                .collect(),
        );
    }
    match item.as_value() {
        Some(Toml::String(v)) => json!(v.value()),
        Some(Toml::Boolean(v)) => json!(v.value()),
        Some(Toml::Integer(v)) => json!(v.value()),
        Some(Toml::Float(v)) => json!(v.value()),
        Some(Toml::Array(v)) => Value::Array(v.iter().map(|v| json!(v.as_str())).collect()),
        _ => Value::Null,
    }
}

/// Both preflight and CAS compare the live entries before calling this.
/// A takeover must describe the inverse of the placeholder document, never
/// the original credential maps or their byte lengths.
fn capture_layout(
    doc: &Document<&str>,
    file: &FilePatch,
    after: &Entries,
    changes: &patch::Changes,
    rendered: &str,
) -> Result<CodexLayout, Error> {
    if file.edits.values().all(|edit| edit.secret_refs.is_empty()) {
        return layout::capture(doc, file, changes, rendered);
    }

    let mut prior = entries(doc)?;
    let mut sanitized = file.clone();
    for (id, edit) in &mut sanitized.edits {
        if edit.secret_refs.is_empty() {
            continue;
        }
        let entry = prior.get_mut(id).ok_or(Error::ConcurrentWrite)?;
        for field in ["env", "headers", "http_headers"] {
            if let Some(map) = entry.get_mut(field) {
                let fields = map.as_object_mut().ok_or(Error::UnsafeJournal)?;
                for value in fields.values_mut() {
                    *value = PLACEHOLDER.into();
                }
            }
        }
        edit.previous = Some(entry.clone());
    }
    let replacements = patch::changes(doc, &sanitized, &prior)?;
    let text = patch::apply(doc.raw(), &replacements)?;
    let masked = document(Some(text.as_bytes()))?;
    if entries(&masked)? != prior {
        return Err(Error::VerificationFailed);
    }
    // Recompute spans after substitution. Only accept an inverse that
    // replays byte-for-byte to the actual postimage.
    let edits = patch::changes(&masked, &sanitized, after)?;
    let replay = patch::apply(&text, &edits)?;
    if replay != rendered {
        return Err(Error::UnsupportedTargetShape);
    }
    layout::capture(&masked, &sanitized, &edits, &replay)
}

impl HarnessAdapter for CodexAdapter {
    fn skill_directory(&self) -> &'static str {
        ".agents/skills"
    }
    fn skill_policy(
        &self,
        skill: &hub_core::planner::skills::Skill,
        fields: &mut std::collections::BTreeSet<hub_core::skills::policies::Field>,
        notices: &mut Vec<String>,
    ) {
        use hub_core::skills::policies::Field;
        if skill.manual_only {
            fields.insert(Field::AllowImplicitInvocation);
        }
        if skill.hide_from_menu {
            notices.push(
                "hide_from_menu is unsupported on Codex. Enabled skills remain in the / selector."
                    .into(),
            );
        }
    }
    fn id(&self) -> HarnessId {
        HarnessId::Codex
    }
    fn headers_helper(&self) -> Option<&'static str> {
        Some("http_headers_helper")
    }
    fn binary(&self) -> &'static str {
        "codex"
    }
    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            // Compatibility floors checked against the tagged codex-rs
            // McpServerConfig and RawMcpServerConfig schemas.
            min_versions: &[
                ("command", (0, 40, 0)),
                ("startup_timeout_sec", (0, 40, 0)),
                ("tool_timeout_sec", (0, 40, 0)),
                ("url", (0, 50, 0)),
                ("cwd", (0, 50, 0)),
                ("enabled", (0, 50, 0)),
                ("http_headers", (0, 50, 0)),
                ("auth", (0, 143, 0)),
                ("http_headers_helper", (0, 148, 0)),
                ("http_headers_helper_env_vars", (0, 174, 0)),
            ],
            app_mutable_subfields: &["enabled"],
            reload_requirement: ReloadRequirement::RestartSession,
        }
    }
    fn is_app_managed_mcp(&self, id: &str, _: &Value) -> bool {
        id.eq_ignore_ascii_case("node_repl")
    }
    fn canonical_target_path(&self, paths: &HostPaths) -> Result<PathBuf, Error> {
        paths.harness_destination(&paths.codex_home()?.join("config.toml"))
    }
    fn validate_links(&self, paths: &HostPaths, path: &std::path::Path) -> Result<(), Error> {
        // A linked default config must never turn a named profile into a write target.
        if path.file_name().is_some_and(|name| {
            name.to_string_lossy()
                .to_ascii_lowercase()
                .ends_with(".config.toml")
        }) {
            return Err(Error::InvalidDestination);
        }
        // Called during planning, before apply and inside each CAS attempt.
        // The global path may be linked through a profile or both names
        // may independently resolve to the same ordinary file.
        for (_, profile) in profiles(paths)? {
            if aliases_target(paths, profile, path)? {
                return Err(Error::InvalidDestination);
            }
        }
        Ok(())
    }
    fn read_snapshot(&self, raw: Option<&[u8]>) -> Result<(Entries, ProfileKeys), Error> {
        let doc = document(raw)?;
        let mut embedded = ProfileKeys::new();
        if let Some(profiles) = doc.get("profiles").and_then(Item::as_table_like) {
            for (name, profile) in profiles.iter() {
                if let Some(servers) = profile.get("mcp_servers") {
                    embedded.insert(name.into(), profile_keys(servers));
                }
            }
        }
        Ok((entries(&doc)?, embedded))
    }
    fn read_entries(&self, raw: Option<&[u8]>) -> Result<Entries, Error> {
        entries(&document(raw)?)
    }
    fn render_entry(&self, server: &Server<'_>) -> Result<Value, Error> {
        let transport = |t: &dyn TableLike| {
            t.get("transport")
                .or_else(|| t.get("type"))
                .and_then(Item::as_str)
                .map(|s| s != "stdio")
        };
        let http = server
            .overrides
            .and_then(transport)
            .or_else(|| transport(server.base))
            .unwrap_or_else(|| server.get("url").is_some());
        let key = if http { "url" } else { "command" };
        let endpoint = server
            .get(key)
            .and_then(Item::as_str)
            .filter(|v| !v.trim().is_empty())
            .ok_or(Error::InvalidServer)?;
        if http && !endpoint.starts_with("https://") && !endpoint.starts_with("http://") {
            return Err(Error::InvalidServer);
        }
        let mut entry = json!({(key):endpoint});
        let fields: &[&str] = if http {
            &[
                "auth",
                "http_headers_helper",
                "http_headers_helper_env_vars",
            ]
        } else {
            &["args", "cwd"]
        };
        for &field in fields {
            if let Some(item) = server.get(field) {
                entry[field] = field_value(item);
            }
        }
        for field in [
            "env",
            "headers",
            "http_headers",
            "secret_env",
            "secret_headers",
        ] {
            if let Some(item) = server.get(field) {
                if item.as_table_like().is_some_and(|map| map.is_empty()) {
                    continue;
                }
                let name = if field == "headers" {
                    "http_headers"
                } else {
                    field
                };
                if entry.get(name).is_some() {
                    return Err(Error::InvalidServer);
                }
                entry[name] = field_value(item);
            }
        }
        for key in ["startup_timeout_sec", "tool_timeout_sec"] {
            let seconds = server.get(key).or_else(|| {
                if key == "startup_timeout_sec" {
                    ["timeout_sec", "timeout_seconds", "timeout"]
                        .iter()
                        .find_map(|k| server.get(k))
                } else {
                    None
                }
            });
            if let Some(item) = seconds {
                let n = item
                    .as_integer()
                    .map(|v| v as f64)
                    .or_else(|| item.as_float())
                    .ok_or(Error::InvalidServer)?;
                if !n.is_finite() || n <= 0.0 {
                    return Err(Error::InvalidServer);
                }
                entry[key] = field_value(item);
            }
        }
        Ok(entry)
    }
    fn prepare_patch(&self, raw: Option<&[u8]>, patch: &mut FilePatch) -> Result<(), Error> {
        let doc = document(raw)?;
        let after = planner::patched(
            entries(&doc)?,
            patch,
            self.capabilities().app_mutable_subfields,
        )?;
        let changes = patch::changes(&doc, patch, &after)?;
        let rendered = patch::apply(doc.raw(), &changes)?;
        patch.codex_layout = Some(capture_layout(&doc, patch, &after, &changes, &rendered)?);
        self.render_patch(raw, patch).map(drop)
    }

    fn render_patch(&self, raw: Option<&[u8]>, patch: &FilePatch) -> Result<Vec<u8>, Error> {
        self.check_managed(patch)?;
        let doc = document(raw)?;
        let after = planner::patched(
            entries(&doc)?,
            patch,
            self.capabilities().app_mutable_subfields,
        )?;
        let changes = patch::changes(&doc, patch, &after)?;
        let bytes = match &patch.codex_layout {
            Some(saved) if saved.restoring && !saved.edits.is_empty() => {
                layout::restore(doc.raw(), patch, &after, saved)?
            }
            Some(saved) if !saved.restoring => {
                let rendered = patch::apply(doc.raw(), &changes)?;
                if capture_layout(&doc, patch, &after, &changes, &rendered)? != *saved {
                    return Err(Error::ConcurrentWrite);
                }
                rendered
            }
            _ => patch::apply(doc.raw(), &changes)?,
        }
        .into_bytes();
        if self.read_entries(Some(&bytes))? != after {
            return Err(Error::VerificationFailed);
        }
        Ok(bytes)
    }

    fn warnings(
        &self,
        paths: &HostPaths,
        embedded: &ProfileKeys,
        managed: &Ownership,
    ) -> Result<Vec<String>, Error> {
        let mut warnings = vec![];
        if managed.keys.is_empty() {
            return Ok(warnings);
        }
        for (name, keys) in embedded {
            shadow_warnings(name, keys.as_deref(), managed, &mut warnings);
        }
        for (name, file) in profiles(paths)? {
            // Resolve through the same storage boundary as a harness target.
            // Never read a FIFO, directory or protected runtime file.
            let bytes = paths
                .harness_destination(&file)
                .ok()
                .filter(|p| p.is_file())
                .and_then(|p| fs::read(p).ok());
            let parsed = bytes.as_deref().and_then(|b| document(Some(b)).ok());
            if let Some(profile) = parsed {
                if let Some(servers) = profile.get("mcp_servers") {
                    shadow_warnings(
                        &name,
                        profile_keys(servers).as_deref(),
                        managed,
                        &mut warnings,
                    );
                }
            } else {
                shadow_warnings(&name, None, managed, &mut warnings);
            }
        }
        warnings.sort();
        warnings.dedup();
        Ok(warnings)
    }
}

// canonicalize cannot resolve a dangling final link. Follow its hops as
// well, otherwise the first write could make a profile alias config.toml.
fn aliases_target(
    paths: &HostPaths,
    mut profile: PathBuf,
    target: &std::path::Path,
) -> Result<bool, Error> {
    match fs::canonicalize(&profile) {
        Ok(resolved) => return Ok(resolved == target),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error.into()),
    }
    for _ in 0..40 {
        match fs::read_link(&profile) {
            Ok(link) => {
                profile = profile
                    .parent()
                    .ok_or(Error::InvalidDestination)?
                    .join(link)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return paths.missing_harness_alias(&profile, target);
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(Error::InvalidDestination)
}

fn profiles(paths: &HostPaths) -> Result<Vec<(String, PathBuf)>, Error> {
    let dir = match fs::read_dir(paths.codex_home()?) {
        Ok(dir) => dir,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    let mut profiles = vec![];
    for file in dir {
        let file = file?;
        let name = file.file_name().to_string_lossy().into_owned();
        if let Some((profile, suffix)) =
            name.split_at_checked(name.len().saturating_sub(".config.toml".len()))
        {
            if !profile.is_empty() && suffix.eq_ignore_ascii_case(".config.toml") {
                profiles.push((profile.into(), file.path()));
            }
        }
    }
    Ok(profiles)
}

fn profile_keys(servers: &Item) -> Option<Vec<String>> {
    Some(
        servers
            .as_table_like()?
            .iter()
            .map(|(key, _)| key.to_owned())
            .collect(),
    )
}

fn shadow_warnings(
    name: &str,
    servers: Option<&[String]>,
    managed: &Ownership,
    warnings: &mut Vec<String>,
) {
    let profile = redact::text(&name.escape_default().to_string());
    let Some(servers) = servers else {
        warnings.push(format!("Cannot inspect Codex profile {profile}"));
        return;
    };
    for key in managed.keys.keys().filter(|id| servers.contains(id)) {
        warnings.push(format!(
            "Codex profile {profile} shadows managed server {}",
            redact::text(key)
        ));
    }
}

// The generated tables have a narrow ownership boundary. Never take over
// an existing rule or remove a table that gained user-authored fields.
pub(crate) fn disables(
    raw: Option<&[u8]>,
    old: &hub_core::skills::State,
    next: &mut hub_core::skills::State,
) -> Result<Option<Vec<u8>>, Error> {
    disables_with_undo(raw, old, next, &mut Default::default())
}

pub(crate) fn disables_with_undo(
    raw: Option<&[u8]>,
    old: &hub_core::skills::State,
    next: &mut hub_core::skills::State,
    undo: &mut hub_core::skills::ManifestUndo,
) -> Result<Option<Vec<u8>>, Error> {
    let doc = document(raw)?;
    let text =
        std::str::from_utf8(raw.unwrap_or_default()).map_err(|_| Error::UnsupportedTargetShape)?;
    let mut result = text.to_owned();
    let mut remaining = old.tracked_codex_disables.clone();
    let mut removals = Vec::new();
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let block =
        |name: &str| format!("[[skills.config]]{nl}name = \"{name}\"{nl}enabled = false{nl}");
    if let Some(skills) = doc.get("skills") {
        if let Some(config) = table(skills)?.get("config") {
            for rule in config
                .as_array_of_tables()
                .ok_or(Error::UnsupportedTargetShape)?
            {
                let Some(name) = rule.get("name").and_then(Item::as_str) else {
                    continue;
                };
                if remaining.remove(name) {
                    let start = rule.span().ok_or(Error::UnsupportedTargetShape)?.start;
                    let expected = block(name);
                    if rule.len() != 2 || !text[start..].starts_with(&expected) {
                        return Err(Error::SkillConflict);
                    }
                    if !next.tracked_codex_disables.contains(name) {
                        removals.push(start..start + expected.len());
                    }
                } else if old.tracked_codex_disables.contains(name)
                    || next.tracked_codex_disables.remove(name)
                        && rule.get("enabled").and_then(Item::as_bool) != Some(false)
                {
                    return Err(Error::SkillConflict);
                }
            }
        }
    }
    if !remaining.is_empty() {
        return Err(Error::SkillConflict);
    }
    let separator = removals.first().map(|span| span.start);
    for span in removals.into_iter().rev() {
        undo.insertions
            .push((span.start, result[span.clone()].to_owned()));
        result.replace_range(span, "")
    }
    let active = !next.tracked_codex_disables.is_empty();
    next.created_codex_file =
        active && (next.created_codex_file || raw.is_none() || old.created_codex_file);
    next.codex_separator = active && (old.codex_separator || next.codex_separator);
    if !active {
        next.codex_config = None;
        if old.codex_separator {
            if let Some(pos) =
                separator.filter(|&pos| pos == result.len() && result[..pos].ends_with(nl))
            {
                undo.insertions.push((pos - nl.len(), nl.into()));
                result.replace_range(pos - nl.len()..pos, "");
            }
        }
    }
    // Replay removed blocks in their original order. Resolve positions via
    // fresh CST spans so unrelated comments and strings never become syntax.
    let mut insertions = next
        .tracked_codex_disables
        .difference(&old.tracked_codex_disables)
        .collect::<Vec<_>>();
    insertions.sort_by_key(|name| next.codex_slots.get(*name).copied().unwrap_or(usize::MAX));
    for name in insertions {
        hub_core::skills::validate_name(name)?;
        let doc = document(Some(result.as_bytes()))?;
        let rules = doc
            .get("skills")
            .and_then(|v| v.get("config"))
            .and_then(Item::as_array_of_tables);
        let at = next
            .codex_slots
            .get(name)
            .and_then(|slot| rules?.get(*slot)?.span())
            .map(|s| s.start);
        let initial = result.len();
        if let Some(start) = at {
            result.insert_str(start, &block(name));
        } else {
            if !result.is_empty() && !result.ends_with('\n') {
                result.push_str(nl);
                next.codex_separator = true
            }
            result.push_str(&block(name));
        }
        undo.deletions
            .push((at.unwrap_or(initial), result.len() - initial));
    }
    let final_doc = document(Some(result.as_bytes()))?;
    if next.codex_slots.is_empty() && active {
        if next.tracked_codex_disables == old.tracked_codex_disables {
            next.codex_slots.clone_from(&old.codex_slots);
        } else {
            let rules = final_doc
                .get("skills")
                .and_then(|v| v.get("config"))
                .and_then(Item::as_array_of_tables)
                .ok_or(Error::InvalidState)?;
            for (index, rule) in rules.iter().enumerate() {
                if let Some(name) = rule
                    .get("name")
                    .and_then(Item::as_str)
                    .filter(|k| next.tracked_codex_disables.contains(*k))
                {
                    next.codex_slots.insert(name.into(), index);
                }
            }
        }
    }
    if result == text {
        return Ok(raw.map(Vec::from));
    }
    Ok(if old.created_codex_file && result.is_empty() {
        None
    } else {
        Some(result.into_bytes())
    })
}
