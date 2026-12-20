use crate::{json, AdapterCapabilities, HarnessAdapter, HarnessId, ReloadRequirement, Server};
use hub_core::{
    state::{Entries, FilePatch},
    Error, HostPaths,
};
use serde_json::{json, Value};
use std::path::PathBuf;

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

fn document(raw: Option<&[u8]>) -> Result<(Value, bool), Error> {
    let Some(raw) = raw else {
        return Ok((json!({}), false));
    };
    let mut bytes = raw.to_vec();
    let comments = strip_comments(&mut bytes)?;
    let root: Value = serde_json::from_slice(&bytes).map_err(|_| Error::UnsupportedTargetShape)?;
    let obj = root.as_object().ok_or(Error::UnsupportedTargetShape)?;
    if obj
        .iter()
        .any(|(key, value)| key != "mcpServers" || !value.is_object())
    {
        return Err(Error::UnsupportedTargetShape);
    }
    Ok((root, comments))
}

impl HarnessAdapter for AntigravityAdapter {
    fn id(&self) -> HarnessId {
        HarnessId::Antigravity
    }
    fn binary(&self) -> &'static str {
        "agy"
    }
    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            min_versions: &[("command", STRICT_JSON), ("serverUrl", STRICT_JSON)],
            app_mutable_subfields: &["disabled"],
            reload_requirement: ReloadRequirement::RestartPanel,
        }
    }
    fn target_path(&self, paths: &HostPaths) -> Result<PathBuf, Error> {
        let gemini = paths.home()?.join(".gemini");
        let target = paths.harness_destination(&gemini.join("config/mcp_config.json"))?;
        // On migrated installs both names must resolve to the same file.
        // A dangling migration link is harmless before the first sync.
        let legacy = gemini.join("antigravity/mcp_config.json");
        if legacy.is_symlink()
            && legacy.try_exists()?
            && paths.harness_destination(&legacy)? != target
        {
            return Err(Error::PathChanged);
        }
        Ok(target)
    }
    fn read_entries(&self, raw: Option<&[u8]>) -> Result<Entries, Error> {
        json::entries(document(raw)?.0)
    }
    fn read_with_notices(
        &self,
        raw: Option<&[u8]>,
        notices: &mut Vec<String>,
    ) -> Result<Entries, Error> {
        let (root, comments) = document(raw)?;
        if comments {
            notices.push("Antigravity — Legacy JSONC comments will be removed on write. agy 1.5.32+ requires strict JSON.".into());
        }
        json::entries(root)
    }
    fn skip_reason(&self, server: &Server<'_>) -> Option<&'static str> {
        (server.is_http() && server.get("secret_headers").is_some()).then_some(SKIP)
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
        json::render_patch(
            document(raw)?.0,
            raw,
            patch,
            self.capabilities().app_mutable_subfields,
        )
    }
}
