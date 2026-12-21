use crate::{HarnessAdapter, HarnessId};
use hub_core::{
    config::{validate_id, SecretUri},
    state::{helper::header_command, RuntimeSpec},
    Error, HostPaths,
};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};

/// Bind after resolving the effective name, before hashing native entries.
/// The applied snapshot retains the logical entry including cwd and env.
pub fn bind_helpers(
    adapter: &dyn HarnessAdapter,
    paths: &HostPaths,
    exe: &Path,
    id: &str,
    entry: &mut Value,
) -> Result<(), Error> {
    if entry.get("secret_env").is_none() && entry.get("secret_headers").is_none() {
        return Ok(());
    }
    validate_id(id)?;
    let spec = RuntimeSpec::from_entry(entry)?;
    let exe = exe.to_str().ok_or(Error::InvalidDestination)?;
    let root = paths.data_dir().to_str().ok_or(Error::InvalidDataDir)?;
    if !Path::new(exe).is_absolute()
        || [exe, root]
            .iter()
            .any(|s| s.contains("${") || s.contains(char::is_control))
    {
        return Err(Error::InvalidDestination);
    }
    let http = spec.url.is_some();
    let mut args = vec![
        if http { "mcp-headers" } else { "run-mcp" },
        id,
        "--data-dir",
        root,
        "--harness",
        adapter.id().name(),
    ];
    let fields = entry.as_object_mut().ok_or(Error::InvalidServer)?;
    if let Some(url) = &spec.url {
        let digest = hub_core::state::helper::binding(adapter.id(), id, url)?;
        args.extend(["--binding", &digest]);
        fields.shift_remove("secret_headers");
        let key = adapter.headers_helper().ok_or(Error::InvalidServer)?;
        fields.insert(key.into(), header_command(exe, &args)?.into());
    } else {
        for field in ["secret_env", "env", "cwd"] {
            fields.shift_remove(field);
        }
        fields.insert("command".into(), exe.into());
        fields.insert("args".into(), json!(args));
    }
    if adapter.id() == HarnessId::Codex {
        let names = spec
            .secret_env
            .values()
            .chain(spec.secret_headers.values())
            .filter_map(|uri| match uri {
                SecretUri::Env(name) => Some(name),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        if !names.is_empty() {
            let key = if http {
                "http_headers_helper_env_vars"
            } else {
                "env_vars"
            };
            fields.insert(key.into(), json!(names));
        }
    }
    Ok(())
}
