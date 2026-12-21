//! Standalone credentials are a one-way projection of the applied runtime.
//! No environment lookup, editable configuration or credential serialization.
use crate::{
    config::{valid_env_name, SecretUri},
    state::{
        applied_snapshot::PLACEHOLDER, canonical_hash, helper, Entries, FilePatch, HarnessId,
        Journal, Ownership, RuntimeSpec,
    },
    Error,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    Environment,
    Omit,
    Plaintext,
}

pub fn selected(owner: &Ownership, key: &str, server: Option<&str>) -> Result<bool, Error> {
    match server {
        None => Ok(true),
        Some(id) => Ok(owner.logical_name(key)?.eq_ignore_ascii_case(id)),
    }
}

/// A choice without a live key can still need ledger-only cleanup.
pub fn targeted(owner: &Ownership, server: Option<&str>) -> Result<bool, Error> {
    let Some(name) = server else {
        return Ok(!owner.choices.is_empty() || !owner.keys.is_empty());
    };
    let mut found = owner.choices.contains_key(&name.to_ascii_lowercase());
    for key in owner.keys.keys() {
        found |= selected(owner, key, server)?;
    }
    Ok(found)
}

pub fn native(
    harness: HarnessId,
    live: &Value,
    spec: &RuntimeSpec,
    policy: Policy,
    inherit: bool,
    mut read_store: impl FnMut(&str) -> Result<String, Error>,
) -> Result<Option<Value>, Error> {
    let mut entry = live.clone();
    let fields = entry.as_object_mut().ok_or(Error::InvalidState)?;
    if !spec.secret_env.is_empty() {
        if !helper::stdio(live) {
            return Err(Error::InvalidState);
        }
        fields.shift_remove("env_vars");
        fields.shift_remove("args");
        fields.insert(
            "command".into(),
            spec.command.clone().ok_or(Error::InvalidState)?.into(),
        );
        if !spec.args.is_empty() {
            fields.insert("args".into(), json!(spec.args));
        }
        if let Some(cwd) = &spec.cwd {
            fields.insert("cwd".into(), cwd.clone().into());
        }
        if !spec.env.is_empty() {
            fields.insert("env".into(), json!(spec.env));
        }
    }
    if !spec.secret_headers.is_empty() {
        if !helper::headers(live, harness) || live["url"].as_str() != spec.url.as_deref() {
            return Err(Error::InvalidState);
        }
        for k in [
            "headersHelper",
            "http_headers_helper",
            "http_headers_helper_env_vars",
        ] {
            fields.shift_remove(k);
        }
    }
    if helper::stdio(&entry)
        || entry.get("headersHelper").is_some()
        || entry.get("http_headers_helper").is_some()
    {
        return Err(Error::InvalidState);
    }
    if policy == Policy::Omit && spec.has_secrets() {
        return Ok(None);
    }
    // Reserve every fixed name before allocating templates. A later explicit
    // environment binding must not silently supply a different credential.
    let mut used: BTreeMap<String, &SecretUri> = BTreeMap::new();
    let mut templates = Vec::new();
    for (headers, refs) in [(false, &spec.secret_env), (true, &spec.secret_headers)] {
        for (key, uri) in refs {
            let field = match (headers, harness) {
                (false, _) => "env",
                (true, HarnessId::Codex) => "http_headers",
                (true, _) => "headers",
            };
            if harness == HarnessId::Antigravity && !inherit && policy == Policy::Environment {
                entry[field][key] = PLACEHOLDER.into();
                continue;
            }
            let name = match uri {
                SecretUri::Secret {
                    server,
                    key: store_key,
                } if policy == Policy::Plaintext => {
                    let value = read_store(&format!("secret://{server}/{store_key}"))?;
                    literal(&mut entry, field, key, value)?;
                    continue;
                }
                // Templates may reference a different name. Inherited STDIO
                // variables must keep the exact key the child expects.
                SecretUri::Secret {
                    server,
                    key: store_key,
                } if headers || (harness == HarnessId::Claude && !valid_env_name(key)) => {
                    templates.push((field, key, uri, server, store_key));
                    continue;
                }
                SecretUri::Secret { .. } => key,
                SecretUri::Env(name) => name,
            };
            if used
                .insert(name.clone(), uri)
                .is_some_and(|prior| prior != uri)
            {
                return Err(Error::UnsupportedBinding);
            }
            environment(&mut entry, harness, field, key, name, inherit)?;
        }
    }
    for (field, key, uri, server, store_key) in templates {
        let taken = |name: &str| used.get(name).is_some_and(|prior| *prior != uri);
        let mut name = placeholder_name(store_key);
        if taken(&name) {
            let scoped = placeholder_name(&format!("{server}_{store_key}"));
            name = scoped.clone();
            let mut suffix = 2;
            while taken(&name) {
                name = format!("{scoped}_{suffix}");
                suffix += 1;
            }
        }
        environment(&mut entry, harness, field, key, &name, inherit)?;
        used.insert(name, uri);
    }
    Ok(Some(entry))
}

fn placeholder_name(store_key: &str) -> String {
    let mut name = store_key.replace('-', "_");
    if name.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        name.insert(0, '_');
    }
    name
}

fn literal(entry: &mut Value, field: &str, key: &str, text: String) -> Result<(), Error> {
    if text.is_empty() || text.contains('\0') || (field != "env" && text.contains(['\r', '\n'])) {
        return Err(Error::InvalidSecretStore);
    }
    entry[field][key] = text.into();
    Ok(())
}

fn environment(
    entry: &mut Value,
    harness: HarnessId,
    field: &str,
    key: &str,
    name: &str,
    inherit: bool,
) -> Result<(), Error> {
    if !valid_env_name(name) {
        return Err(Error::UnsupportedBinding);
    }
    match harness {
        HarnessId::Claude => entry[field][key] = format!("${{{name}}}").into(),
        HarnessId::Codex if field != "env" => entry["env_http_headers"][key] = name.into(),
        HarnessId::Codex if key == name => {
            if entry.get("env_vars").is_none() {
                entry["env_vars"] = json!([]);
            }
            entry["env_vars"]
                .as_array_mut()
                .ok_or(Error::InvalidState)?
                .push(name.into());
        }
        HarnessId::Antigravity if field == "env" && inherit && key == name => (),
        _ => return Err(Error::UnsupportedBinding),
    }
    Ok(())
}

/// Restore only the exact placeholder slots backed up by this takeover.
/// Journal::validate already binds each URI to transaction, target and server.
pub fn restore_backup(
    journal: &Journal,
    server: &str,
    entry: &mut Value,
    inherit: bool,
    mut read_store: impl FnMut(&str) -> Result<String, Error>,
) -> Result<(), Error> {
    let [file] = journal.files.as_slice() else {
        return Err(Error::InvalidState);
    };
    let edit = file.edits.get(server).ok_or(Error::InvalidState)?;
    if !edit.secret_refs.is_empty() && file.before.keys.contains_key(server) {
        return Err(Error::InvalidState);
    }
    for uri in &edit.secret_refs {
        let (_, key) = uri.as_str().rsplit_once('/').ok_or(Error::InvalidState)?;
        let slots = ["env", "headers", "http_headers"]
            .into_iter()
            .filter(|field| entry[*field][key] == PLACEHOLDER)
            .collect::<Vec<_>>();
        let [field] = slots.as_slice() else {
            return Err(Error::InvalidState);
        };
        let text = read_store(uri.as_str())?;
        if let Some(name) = text.strip_prefix("env://") {
            let map = entry[*field].as_object_mut().ok_or(Error::InvalidState)?;
            map.shift_remove(key);
            if map.is_empty() {
                entry
                    .as_object_mut()
                    .ok_or(Error::InvalidState)?
                    .shift_remove(*field);
            }
            environment(entry, file.harness, field, key, name, inherit)?;
        } else {
            literal(entry, field, key, text)?;
        }
    }
    Ok(())
}

/// Only fingerprints of the standalone postimages belong in history.
/// A rollback must prove it still has the same live bytes before claiming them.
pub fn verified_postimages(journal: &Journal, entries: &Entries) -> Result<FilePatch, Error> {
    let [file] = journal.files.as_slice() else {
        return Err(Error::InvalidState);
    };
    let mut forward = file.clone();
    for (id, expected) in &journal.detached {
        let live = entries.get(id).ok_or(Error::StaleTransaction)?;
        if canonical_hash(live, file.harness.mutable_fields()) != *expected {
            return Err(Error::StaleTransaction);
        }
        forward.edits.get_mut(id).ok_or(Error::InvalidState)?.new = Some(live.clone());
    }
    // Omitted entries keep new = None. Target::rollback requires absence,
    // including case variants, and the harness CAS rechecks it at install.
    Ok(forward)
}

#[test]
fn inherited_stdio_never_renames_or_normalizes_a_binding() {
    for harness in [HarnessId::Codex, HarnessId::Antigravity] {
        for (key, name) in [("FIELD", "OTHER"), ("bad-name", "bad-name"), ("2nd", "2nd")] {
            let mut entry = json!({"command":"runner"});
            assert!(matches!(
                environment(&mut entry, harness, "env", key, name, true),
                Err(Error::UnsupportedBinding)
            ));
        }
    }
}
