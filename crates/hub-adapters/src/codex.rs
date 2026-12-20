use crate::{AdapterCapabilities, HarnessAdapter, HarnessId, ReloadRequirement, Server};
use hub_core::{
    planner, redact,
    state::{Entries, FilePatch, Ownership},
    Error, HostPaths,
};
use serde_json::{json, Value};
use std::{fs, io, path::PathBuf};
use toml_edit::{Document, Item, TableLike, Value as Toml};

mod patch;

pub struct CodexAdapter;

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
        for (id, item) in table(servers)?.iter() {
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

impl HarnessAdapter for CodexAdapter {
    fn id(&self) -> HarnessId {
        HarnessId::Codex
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
    fn target_path(&self, paths: &HostPaths) -> Result<PathBuf, Error> {
        let path = paths.harness_destination(&paths.codex_home()?.join("config.toml"))?;
        // A linked default config must never turn a named profile into a write target.
        if path.file_name().is_some_and(|name| {
            name.to_string_lossy()
                .to_ascii_lowercase()
                .ends_with(".config.toml")
        }) {
            return Err(Error::InvalidDestination);
        }
        Ok(path)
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
        // As in PR 3, populated env/header maps are preview-only until
        // backup secret references are available. Never silently drop one.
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
    fn render_patch(&self, raw: Option<&[u8]>, patch: &FilePatch) -> Result<Vec<u8>, Error> {
        self.check_managed(patch)?;
        let doc = document(raw)?;
        let after = planner::patched(
            entries(&doc)?,
            patch,
            self.capabilities().app_mutable_subfields,
        )?;
        let bytes = patch::render(&doc, patch, &after)?;
        if self.read_entries(Some(&bytes))? != after {
            return Err(Error::VerificationFailed);
        }
        Ok(bytes)
    }

    fn warnings(&self, paths: &HostPaths, managed: &Ownership) -> Result<Vec<String>, Error> {
        let mut warnings = vec![];
        if managed.keys.is_empty() {
            return Ok(warnings);
        }
        let profiles = match fs::read_dir(paths.codex_home()?) {
            Ok(dir) => dir,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(warnings),
            Err(e) => return Err(e.into()),
        };
        for file in profiles {
            let file = file?;
            let name = file.file_name();
            let Some(profile) = name
                .to_str()
                .and_then(|n| n.strip_suffix(".config.toml"))
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if !file.file_type()?.is_file() {
                continue;
            }
            let profile = redact::text(&profile.escape_default().to_string());
            let read = fs::read(file.path())
                .map_err(Error::from)
                .and_then(|bytes| self.read_entries(Some(&bytes)));
            match read {
                Ok(overrides) => {
                    for id in managed.keys.keys().filter(|id| overrides.contains_key(*id)) {
                        warnings.push(format!(
                            "Codex profile {profile} shadows managed server {}",
                            redact::text(id)
                        ));
                    }
                }
                Err(_) => warnings.push(format!("Cannot inspect Codex profile {profile}")),
            }
        }
        warnings.sort();
        Ok(warnings)
    }
}
