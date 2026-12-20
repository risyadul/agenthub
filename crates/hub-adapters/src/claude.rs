use crate::json;
use crate::{AdapterCapabilities, HarnessAdapter, HarnessId, ReloadRequirement, Server};
use hub_core::{
    state::{Entries, FilePatch},
    Error, HostPaths,
};
use serde_json::{json, Value};
use std::path::PathBuf;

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
        json::entries(document(raw)?)
    }

    fn render_entry(&self, server: &Server<'_>) -> Result<Value, Error> {
        let mut value = if server.is_http() {
            json!({"type":"http","url":server.http_url()?})
        } else {
            json::stdio(server)?
        };
        json::add_maps(&mut value, server);
        if let Some(seconds) = server.timeout_seconds() {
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
        let output = json::render_patch(document(raw)?, raw, patch, &[])?;
        self.validate_target_shape(&output)?;
        Ok(output)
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
