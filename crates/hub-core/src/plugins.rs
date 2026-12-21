//! Read-only plugin inventory. Never run a plugin or expand environment
//! variables to compare endpoints. Names, credentials and timeouts are not keys.
use crate::{state::HarnessId, Error, HostPaths};
use regex::Regex;
use serde_json::Value;
use std::{collections::BTreeSet, fs, path::Path, sync::LazyLock};
use toml_edit::DocumentMut;
mod files;
use files::Files;
use Error::UnsupportedTargetShape as Invalid;

#[derive(Eq, PartialEq, Ord, PartialOrd)]
enum Endpoint {
    Http(String),
    Stdio(String, Vec<String>),
}

fn http(url: &str) -> Option<String> {
    static USERINFO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\A(?:[A-Za-z0-9._~!$&'()*+,;=:-]|%[0-9A-Fa-f]{2})*@\z").unwrap()
    });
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
    // Validate the entire host and optional port before stripping anything.
    // Reuse the managed endpoint grammar only for this part, preserving the
    // plugin's userinfo, path, and query verbatim.
    if (!user.is_empty() && !USERINFO.is_match(user))
        || !crate::redact::public_endpoint(&format!("{scheme}://{host}"))
    {
        return None;
    }
    let host = host
        .strip_suffix(default)
        .unwrap_or(host)
        .to_ascii_lowercase();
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

    /// Codex stores plugin toggles in the MCP target itself. Use the
    /// adapter's validated snapshot, including when config.toml is linked.
    /// Installations and manifest files retain their no-follow checks.
    pub fn discover(
        paths: &HostPaths,
        harness: HarnessId,
        target: Option<&[u8]>,
    ) -> Result<Self, Error> {
        // No plugin paths, parser details or untrusted values in diagnostics.
        Self::inventory(&Files(paths), harness, target).map_err(|e| match e {
            Error::AmbiguousPluginVersion => e,
            _ => Invalid,
        })
    }

    fn inventory(
        files: &Files<'_>,
        harness: HarnessId,
        target: Option<&[u8]>,
    ) -> Result<Self, Error> {
        let root = files.absolute(&match harness {
            HarnessId::Claude => files.0.home()?.join(".claude"),
            HarnessId::Codex => files.0.codex_home()?.to_owned(),
            HarnessId::Antigravity => files.0.home()?.join(".gemini/config"),
        })?;
        let mut plugins = Self::default();
        let enabled = toggles(files, &root, harness, target)?;
        if enabled.is_empty() {
            return Ok(plugins);
        }
        let dir = root.join("plugins");
        let installed = if harness == HarnessId::Claude {
            files.json(&dir.join("installed_plugins.json"))?
        } else {
            None
        };
        let records = installed
            .as_ref()
            .map(|doc| doc["plugins"].as_object().ok_or(Invalid))
            .transpose()?;
        for id in enabled {
            if id.contains(['/', '\\', ':'])
                || id
                    .split('@')
                    .any(|s| s.is_empty() || s.ends_with(['.', ' ']))
            {
                return Err(Invalid);
            }
            if let Some(list) = records.and_then(|map| map.get(&id)) {
                if let Some(path) = user_install(files, list)? {
                    plugins.load_version(files, &path, harness)?;
                }
                continue;
            }
            let base = match id.split_once('@') {
                Some((name, market)) if harness != HarnessId::Antigravity => {
                    dir.join("cache").join(market).join(name)
                }
                _ => dir.join(id),
            };
            let Some(pin) = files.directory(&base)? else {
                continue;
            };
            // Direct installations own their root. Their example and tool
            // directories are never candidates for active installations.
            if !plugins.load(files, &base, harness)? && harness != HarnessId::Antigravity {
                plugins.load_cache(files, &base, harness, pin.names()?)?;
            }
            pin.verify(&base)?;
        }
        Ok(plugins)
    }

    fn load_version(
        &mut self,
        files: &Files<'_>,
        path: &Path,
        harness: HarnessId,
    ) -> Result<(), Error> {
        let pin = files.directory(path)?.ok_or(Invalid)?;
        if !self.load(files, path, harness)? {
            return Err(Invalid);
        }
        pin.verify(path)
    }

    fn load_cache(
        &mut self,
        files: &Files<'_>,
        base: &Path,
        harness: HarnessId,
        names: Vec<std::ffi::OsString>,
    ) -> Result<(), Error> {
        if names.iter().any(|n| n == "current") {
            let pointer = base.join("current");
            let path = if fs::symlink_metadata(&pointer)?.is_symlink() {
                let target = fs::read_link(&pointer)?;
                if target.is_absolute() {
                    files.absolute(&target)?
                } else if files::relative(&target) {
                    base.join(target)
                } else {
                    return Err(Invalid);
                }
            } else {
                pointer
            };
            if path.parent() != Some(base) {
                return Err(Invalid);
            }
            self.load_version(files, &path, harness)?;
        } else {
            let mut found = false;
            for name in names {
                if name.to_string_lossy().starts_with('.') {
                    continue;
                }
                let path = base.join(name);
                if fs::symlink_metadata(&path)?.is_file() {
                    continue;
                }
                let version = files.directory(&path)?.ok_or(Invalid)?;
                if self.load(files, &path, harness)? {
                    if found {
                        return Err(Error::AmbiguousPluginVersion);
                    }
                    found = true;
                }
                version.verify(&path)?;
            }
        }
        Ok(())
    }

    fn load(&mut self, files: &Files<'_>, root: &Path, harness: HarnessId) -> Result<bool, Error> {
        let manifests: &[&str] = match harness {
            HarnessId::Claude => &[".claude-plugin/plugin.json"],
            HarnessId::Codex => &[".codex-plugin/plugin.json", ".claude-plugin/plugin.json"],
            HarnessId::Antigravity => &["plugin.json", ".antigravity-plugin/plugin.json"],
        };
        let mut found = false;
        for manifest in manifests {
            let Some(doc) = files.json(&root.join(manifest))? else {
                continue;
            };
            found = true;
            let Some(source) = doc.get("mcpServers") else {
                continue;
            };
            for value in source
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(source))
            {
                if let Some(file) = value.as_str().map(Path::new) {
                    if !files::relative(file) {
                        return Err(Invalid);
                    }
                    self.extend(&files.json(&root.join(file))?.ok_or(Invalid)?)?;
                } else {
                    self.extend(value)?;
                }
            }
        }
        if harness == HarnessId::Antigravity {
            let overlay = files.json(&root.join("com.google.antigravity/mcp_config.json"))?;
            let doc = match overlay {
                Some(doc) => Some(doc),
                None => files.json(&root.join("mcp_config.json"))?,
            };
            if let Some(doc) = doc {
                self.extend(&doc)?;
                found = true;
            }
        }
        if let Some(doc) = files.json(&root.join(".mcp.json"))? {
            self.extend(&doc)?;
            found = true;
        }
        Ok(found)
    }

    fn extend(&mut self, doc: &Value) -> Result<(), Error> {
        let map = doc
            .get("mcpServers")
            .unwrap_or(doc)
            .as_object()
            .ok_or(Invalid)?;
        for (name, entry) in map {
            if name.trim().is_empty()
                || ["command", "url", "serverUrl"]
                    .iter()
                    .filter(|key| entry.get(**key).is_some())
                    .count()
                    != 1
                || entry
                    .get("command")
                    .is_some_and(|v| v.as_str().is_none_or(|s| s.trim().is_empty()))
                || entry.get("args").is_some_and(|a| {
                    a.as_array()
                        .is_none_or(|args| args.iter().any(|v| !v.is_string()))
                })
                || ["disabled", "enabled"]
                    .iter()
                    .any(|key| entry.get(*key).is_some_and(|v| !v.is_boolean()))
            {
                return Err(Invalid);
            }
            let key = endpoint(entry).ok_or(Invalid)?;
            if entry["disabled"] != true && entry["enabled"] != false {
                self.0.insert(key);
            }
        }
        Ok(())
    }
}

fn user_install(files: &Files<'_>, list: &Value) -> Result<Option<std::path::PathBuf>, Error> {
    let records = list.as_array().filter(|a| !a.is_empty()).ok_or(Invalid)?;
    let mut user = None;
    for record in records {
        match record.get("scope") {
            Some(scope) if matches!(scope.as_str(), Some("project" | "local" | "managed")) => {
                continue
            }
            Some(scope) if scope != "user" => return Err(Invalid),
            _ => (),
        }
        let path = files.absolute(Path::new(record["installPath"].as_str().ok_or(Invalid)?))?;
        if user.replace(path).is_some() {
            return Err(Invalid);
        }
    }
    Ok(user)
}

fn toggles(
    files: &Files<'_>,
    root: &Path,
    harness: HarnessId,
    target: Option<&[u8]>,
) -> Result<Vec<String>, Error> {
    let mut enabled = Vec::new();
    if harness == HarnessId::Codex {
        if let Some(raw) = target {
            let doc = std::str::from_utf8(raw)
                .map_err(|_| Invalid)?
                .trim_start_matches('\u{feff}')
                .parse::<DocumentMut>()
                .map_err(|_| Invalid)?;
            if let Some(plugins) = doc.get("plugins") {
                for (id, item) in plugins.as_table_like().ok_or(Invalid)?.iter() {
                    let table = item.as_table_like().ok_or(Invalid)?;
                    if let Some(flag) = table.get("enabled") {
                        if flag.as_bool().ok_or(Invalid)? {
                            enabled.push(id.to_owned());
                        }
                    }
                }
            }
        }
    } else {
        let (file, field) = if harness == HarnessId::Claude {
            ("settings.json", "enabledPlugins")
        } else {
            ("config.json", "plugins")
        };
        if let Some(doc) = files.json(&root.join(file))? {
            if let Some(plugins) = doc.get(field) {
                for (id, item) in plugins.as_object().ok_or(Invalid)? {
                    if item
                        .as_bool()
                        .or_else(|| item["enabled"].as_bool())
                        .ok_or(Invalid)?
                    {
                        enabled.push(id.clone());
                    }
                }
            }
        }
    }
    Ok(enabled)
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
    fn r2_block_004_validate_authority_before_folding_ports() {
        for authority in [
            "example.invalid:8443:443",
            "example.invalid:",
            "example.invalid:+443",
            "example.invalid:65536",
            "example.invalid:port",
            "example.invalid:443:443",
            "[::1]:8443:443",
            "[::1]:",
            "[::1]extra",
            "[:::1]",
            "::1",
            "[::1",
            "one@two@example.invalid",
            "bad%zz@example.invalid",
            "name@:443",
        ] {
            assert!(
                http(&format!("https://{authority}/tools")).is_none(),
                "{authority}"
            );
        }
        assert_eq!(
            http("HTTPS://Team%40A@[2001:DB8::1]:443/Tools/?q=A%2F:443"),
            Some("https://Team%40A@[2001:db8::1]/Tools?q=A%2F:443".into())
        );
        assert_eq!(
            http("https://EXAMPLE.invalid:8443/tools/"),
            Some("https://example.invalid:8443/tools".into())
        );
    }

    #[test]
    fn logical_and_emitted_commands_keep_argv_boundaries() {
        let mut plugins = Plugins::default();
        plugins.extend(&json!({"demo":{"command":"npx","args":["-y","@example/tools@latest","a b"]},"other":{"command":"uvx","args":["Example_Tool"]}})).unwrap();
        let logical = json!({"command":"npx","args":["@example/tools","a b"]});
        let other = json!({"command":"npx","args":["@example/tools","a","b"]});
        assert!(plugins.covers(&logical, &other));
        assert!(plugins.covers(&other, &logical));
        assert!(!plugins.covers(&other, &other));
        assert!(plugins.covers(&json!({"command":"uvx","args":["example-tool"]}), &other));
    }
}
