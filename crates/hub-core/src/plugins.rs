//! Read-only plugin inventory. Never run a plugin or expand environment
//! variables to compare endpoints. Names, credentials and timeouts are not keys.
use crate::{state::HarnessId, Error, HostPaths};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};
use toml_edit::{DocumentMut, Item};

#[derive(Eq, PartialEq, Ord, PartialOrd)]
enum Endpoint {
    Http(String),
    Stdio(String, Vec<String>),
}

pub(crate) fn http(url: &str) -> Option<String> {
    // Avoid URL serializers that collapse dot segments or rewrite escapes.
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let default = match scheme.as_str() {
        "https" => ":443",
        "http" => ":80",
        _ => return None,
    };
    let (authority, suffix) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let (user, host) = authority.split_at(authority.rfind('@').map_or(0, |n| n + 1));
    let host = host
        .strip_suffix(default)
        .unwrap_or(host)
        .to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let (path, query) = suffix.split_at(suffix.find(['?', '#']).unwrap_or(suffix.len()));
    let path = path.strip_suffix('/').unwrap_or(path);
    Some(format!("{scheme}://{user}{host}{path}{query}"))
}

fn endpoint(entry: &Value) -> Option<Endpoint> {
    if let Some(url) = entry.get("url").or_else(|| entry.get("serverUrl")) {
        return http(url.as_str()?).map(Endpoint::Http);
    }
    let command = entry.get("command")?.as_str()?;
    let mut args = match entry.get("args") {
        Some(args) => serde_json::from_value::<Vec<String>>(args.clone()).ok()?,
        None => vec![],
    };
    // Only normalize the runner's package operand. Retain every server
    // argument, including flags, their order and individual argv boundaries.
    if command == "npx" {
        while matches!(args.first().map(String::as_str), Some("-y" | "--yes")) {
            args.remove(0);
        }
        if let Some(package) = args.first_mut() {
            if let Some(name) = package.strip_suffix("@latest") {
                *package = name.to_owned();
            }
        }
    } else if command == "uvx" {
        if let Some(package) = args
            .first_mut()
            .filter(|s| !s.starts_with('-') && !s.contains(['/', '\\', ':']))
        {
            let end = package
                .find(['@', '=', '<', '>', '['])
                .unwrap_or(package.len());
            let name = package[..end].to_ascii_lowercase().replace(['_', '.'], "-");
            package.replace_range(..end, &name);
        }
    }
    Some(Endpoint::Stdio(command.into(), args))
}

#[derive(Default)]
pub struct Plugins(BTreeSet<Endpoint>);

impl Plugins {
    pub fn contains(&self, entry: &Value) -> bool {
        !self.0.is_empty() && endpoint(entry).is_some_and(|key| self.0.contains(&key))
    }

    pub fn covers(&self, logical: &Value, emitted: &Value) -> bool {
        self.contains(logical) || self.contains(emitted)
    }

    pub fn discover(paths: &HostPaths, harness: HarnessId) -> Result<Self, Error> {
        let mut plugins = Self::default();
        let root = match harness {
            HarnessId::Claude => paths.home()?.join(".claude"),
            HarnessId::Codex => paths.codex_home()?.to_owned(),
            HarnessId::Antigravity => paths.home()?.join(".gemini/config"),
        };
        let dir = root.join("plugins");
        let mut enabled = Vec::new();
        match harness {
            HarnessId::Codex => {
                if let Some(raw) = read(paths, &root.join("config.toml"))? {
                    let doc = raw
                        .trim_start_matches('\u{feff}')
                        .parse::<DocumentMut>()
                        .map_err(|_| Error::UnsupportedTargetShape)?;
                    if let Some(table) = doc.get("plugins").and_then(Item::as_table_like) {
                        for (id, item) in table.iter() {
                            if item.get("enabled").and_then(Item::as_bool) == Some(true) {
                                enabled.push(id.to_owned());
                            }
                        }
                    }
                }
            }
            _ => {
                let (file, field) = if harness == HarnessId::Claude {
                    ("settings.json", "enabledPlugins")
                } else {
                    ("config.json", "plugins")
                };
                let config = json(paths, &root.join(file))?;
                if let Some(table) = config[field].as_object() {
                    for (id, item) in table {
                        if item.as_bool().or_else(|| item["enabled"].as_bool()) == Some(true) {
                            enabled.push(id.clone());
                        }
                    }
                }
            }
        }
        if enabled.is_empty() {
            return Ok(plugins);
        }
        let installed = if harness == HarnessId::Claude {
            json(paths, &dir.join("installed_plugins.json"))?
        } else {
            Value::Null
        };
        for id in enabled {
            if id.contains(['/', '\\', ':']) || id.split('@').any(|s| matches!(s, "" | "." | ".."))
            {
                continue;
            }
            if let Some(records) = installed["plugins"][&id].as_array() {
                for record in records
                    .iter()
                    .filter(|v| v["scope"] == "user" || v["scope"].is_null())
                {
                    if let Some(path) = record["installPath"]
                        .as_str()
                        .map(Path::new)
                        .filter(|p| p.is_absolute())
                    {
                        plugins.load(paths, path, harness)?;
                    }
                }
                continue;
            }
            let base = match id.split_once('@') {
                Some((name, market)) if harness != HarnessId::Antigravity => {
                    dir.join("cache").join(market).join(name)
                }
                _ => dir.join(&id),
            };
            if !base.is_dir() {
                continue;
            }
            plugins.load(paths, &base, harness)?;
            if harness != HarnessId::Antigravity {
                // Caches keep historical versions. Prefer the current link,
                // otherwise use the most recently installed directory.
                if let Some(version) = current_version(&base)? {
                    plugins.load(paths, &version, harness)?;
                }
            }
        }
        Ok(plugins)
    }

    fn load(&mut self, paths: &HostPaths, root: &Path, harness: HarnessId) -> Result<(), Error> {
        let manifests: &[&str] = match harness {
            HarnessId::Claude => &[".claude-plugin/plugin.json"],
            HarnessId::Codex => &[".codex-plugin/plugin.json", ".claude-plugin/plugin.json"],
            HarnessId::Antigravity => &["plugin.json", ".antigravity-plugin/plugin.json"],
        };
        for manifest in manifests {
            let doc = json(paths, &root.join(manifest))?;
            let source = &doc["mcpServers"];
            for value in source
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(source))
            {
                if let Some(file) = value.as_str().map(Path::new) {
                    if file.components().all(|c| {
                        matches!(
                            c,
                            std::path::Component::Normal(_) | std::path::Component::CurDir
                        )
                    }) {
                        self.extend(&json(paths, &root.join(file))?);
                    }
                } else if value.is_object() {
                    self.extend(value);
                }
            }
        }
        if harness == HarnessId::Antigravity {
            let overlay = root.join("com.google.antigravity/mcp_config.json");
            self.extend(&json(
                paths,
                &if overlay.is_file() {
                    overlay
                } else {
                    root.join("mcp_config.json")
                },
            )?);
        }
        self.extend(&json(paths, &root.join(".mcp.json"))?);
        Ok(())
    }

    fn extend(&mut self, doc: &Value) {
        if let Some(map) = doc.get("mcpServers").unwrap_or(doc).as_object() {
            self.0.extend(
                map.values()
                    .filter(|v| v["disabled"] != true && v["enabled"] != false)
                    .filter_map(endpoint),
            );
        }
    }
}

fn current_version(base: &Path) -> Result<Option<PathBuf>, Error> {
    let mut newest = None;
    for item in fs::read_dir(base)? {
        let item = item?;
        if !item.path().is_dir() || item.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if item.file_name() == "current" {
            return Ok(Some(item.path()));
        }
        let version = (item.metadata()?.modified()?, item.path());
        newest = newest.max(Some(version));
    }
    Ok(newest.map(|(_, path)| path))
}

fn read(paths: &HostPaths, path: &Path) -> Result<Option<String>, Error> {
    match fs::metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
        Ok(meta) if !meta.is_file() => Err(Error::UnsupportedTargetShape),
        Ok(_) => Ok(Some(fs::read_to_string(paths.harness_destination(path)?)?)),
    }
}

fn json(paths: &HostPaths, path: &Path) -> Result<Value, Error> {
    match read(paths, path)? {
        None => Ok(Value::Null),
        Some(raw) => serde_json::from_str(raw.trim_start_matches('\u{feff}'))
            .map_err(|_| Error::UnsupportedTargetShape),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_scheme_host_default_port_and_trailing_slash_fold() {
        let base = http("HTTPS://User@EXAMPLE.invalid:443/Api/?q=a/");
        assert_eq!(base, http("https://User@example.invalid/Api?q=a/"));
        assert_eq!(http("HTTP://[::1]:80/"), http("http://[::1]"));
        for other in [
            "user@example.invalid/Api?q=a/",
            "User@example.invalid/api?q=a/",
            "User@example.invalid:8443/Api?q=a/",
            "User@example.invalid/Api?q=a",
            "User@example.invalid/x/../Api?q=a/",
            "User@example.invalid/Api?Q=a/",
        ] {
            assert_ne!(base, http(&format!("https://{other}")));
        }
    }

    #[test]
    fn logical_and_emitted_commands_keep_argv_boundaries() {
        let mut plugins = Plugins::default();
        plugins.extend(&json!({"demo":{"command":"npx","args":["-y","@example/tools@latest","a b"]},"other":{"command":"uvx","args":["Example_Tool"]}}));
        let logical = json!({"command":"npx","args":["@example/tools","a b"]});
        let other = json!({"command":"npx","args":["@example/tools","a","b"]});
        assert!(plugins.covers(&logical, &other));
        assert!(plugins.covers(&other, &logical));
        assert!(!plugins.covers(&other, &other));
        assert!(plugins.covers(&json!({"command":"uvx","args":["example-tool"]}), &other));
    }
}
