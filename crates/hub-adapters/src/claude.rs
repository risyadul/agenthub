use crate::{AdapterCapabilities, HarnessAdapter, HarnessId, ReloadRequirement, Server};
use hub_core::{
    planner,
    state::{Entries, FilePatch},
    Error, HostPaths,
};
use serde::Serialize;
use serde_json::{json, ser::PrettyFormatter, Serializer, Value};
use std::path::PathBuf;
use toml_edit::Item;

pub struct ClaudeAdapter;

fn document(raw: Option<&[u8]>) -> Result<Value, Error> {
    let Some(bytes) = raw else {
        return Ok(json!({}));
    };
    // With arbitrary_precision, serde_json interprets an object whose
    // first key is this internal marker as a number. Check the first string
    // after each opening brace before that distinction is lost. Let the
    // JSON decoder handle escaped spellings of the key as well.
    if bytes.split(|b| *b == b'{').skip(1).any(|part| {
        serde_json::Deserializer::from_slice(part)
            .into_iter::<String>()
            .next()
            .is_some_and(|key| key.is_ok_and(|s| s == "$serde_json::private::Number"))
    }) {
        return Err(Error::UnsupportedTargetShape);
    }
    let root: Value = serde_json::from_slice(bytes).map_err(|_| Error::UnsupportedTargetShape)?;
    if !root.is_object()
        || root
            .get("mcpServers")
            .is_some_and(|servers| !servers.is_object())
    {
        return Err(Error::UnsupportedTargetShape);
    }
    Ok(root)
}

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

impl HarnessAdapter for ClaudeAdapter {
    fn id(&self) -> HarnessId {
        HarnessId::Claude
    }
    fn binary(&self) -> &'static str {
        "claude"
    }
    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            min_versions: &[("command", (1, 0, 0)), ("url", (1, 0, 0))],
            app_mutable_subfields: &[],
            reload_requirement: ReloadRequirement::ReconnectMcp,
        }
    }
    fn target_path(&self, paths: &HostPaths) -> Result<PathBuf, Error> {
        paths.harness_destination(&paths.home()?.join(".claude.json"))
    }
    fn read_entries(&self, raw: Option<&[u8]>) -> Result<Entries, Error> {
        let mut root = document(raw)?;
        match root.get_mut("mcpServers") {
            None => Ok(Entries::new()),
            Some(v) => serde_json::from_value(v.take()).map_err(|_| Error::UnsupportedTargetShape),
        }
    }

    fn render_entry(&self, server: &Server<'_>) -> Result<Value, Error> {
        let transport = |table: &dyn toml_edit::TableLike| {
            table
                .get("transport")
                .or_else(|| table.get("type"))
                .and_then(Item::as_str)
                .map(|s| s != "stdio")
        };
        let http = server
            .overrides
            .and_then(transport)
            .or_else(|| transport(server.base))
            .unwrap_or_else(|| server.get("url").is_some());
        let required = |key| {
            server
                .get(key)
                .and_then(Item::as_str)
                .filter(|v| !v.trim().is_empty())
                .ok_or(Error::InvalidServer)
        };
        let mut value = if http {
            // Native OAuth uses the URL alone. Never synthesize auth headers.
            let url = required("url")?;
            if !url.starts_with("https://") && !url.starts_with("http://") {
                return Err(Error::InvalidServer);
            }
            json!({"type":"http","url":url})
        } else {
            let mut entry = json!({"command":required("command")?});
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
            entry
        };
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
                // Keep unsafe desired values only for the redacted preview.
                // The planner and journal both refuse to commit them.
                value[field] = Value::Object(
                    map.iter()
                        .map(|(k, v)| (k.into(), json!(v.as_str())))
                        .collect(),
                );
            }
        }
        if let Some(seconds) = [
            "timeout_sec",
            "timeout_seconds",
            "startup_timeout_sec",
            "timeout",
        ]
        .iter()
        .find_map(|key| server.get(key))
        {
            let ms = seconds
                .as_integer()
                .filter(|n| *n > 0)
                .and_then(|n| n.checked_mul(1000))
                .ok_or(Error::InvalidServer)?;
            value["timeout"] = ms.into();
        }
        Ok(value)
    }

    fn render_patch(&self, raw: Option<&[u8]>, patch: &FilePatch) -> Result<Vec<u8>, Error> {
        let mut root = document(raw)?;
        let after = planner::patched(self.read_entries(raw)?, patch, &[])?;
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
        // Removing a key can promote a reserved numeric marker to first
        // position. Never install a document the adapter cannot reopen.
        self.validate_target_shape(&bytes)?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::config::{Config, Kind};
    #[test]
    fn identical_takeover_cannot_claim_a_concurrent_edit() {
        use hub_core::{
            fs::{CasFileWriter, ProcessLock},
            planner::Resolution,
            HostEnv,
        };
        use std::collections::BTreeMap;
        let temp = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let paths = HostPaths::resolve(&HostEnv::isolated(temp.path())).unwrap();
        let lock = ProcessLock::lock(&paths).unwrap();
        let path = ClaudeAdapter.target_path(&paths).unwrap();
        let entries = Entries::from([("demo".into(), json!({"command":"fixture"}))]);
        let plan = ClaudeAdapter
            .plan(
                path.clone(),
                &entries,
                &Default::default(),
                entries.clone(),
                &BTreeMap::from([("demo".into(), Resolution::Takeover)]),
            )
            .unwrap();
        let concurrent = br#"{"mcpServers":{"demo":{"command":"externally-edited"}}}"#;
        CasFileWriter::default()
            .update(&path, |_| Ok(concurrent.to_vec()))
            .unwrap();
        assert!(matches!(
            ClaudeAdapter.apply(&paths, &lock, &plan.patch),
            Err(Error::ConcurrentWrite)
        ));
        assert_eq!(std::fs::read(path).unwrap(), concurrent);
    }

    #[test]
    fn oauth_is_native_and_timeout_is_in_milliseconds() {
        let config=Config::parse(Kind::Mcp,"schema_version=1\n[servers.example]\ntransport='streamable-http'\nurl='https://example.invalid/mcp'\nauth='oauth'\ntimeout_sec=12\n[servers.example.harnesses.claude]\nname='custom'").unwrap();
        let entries = ClaudeAdapter.desired(&config).unwrap();
        assert_eq!(
            entries["custom"],
            json!({"type":"http","url":"https://example.invalid/mcp","timeout":12000})
        );
        let version = crate::DetectedVersion {
            version: (0, 1, 0),
            mtime: std::time::UNIX_EPOCH,
        };
        assert!(ClaudeAdapter.check_version(version, &entries).is_err());
    }
}
