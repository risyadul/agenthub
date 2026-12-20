use super::*;
use axum::body::Bytes;
use axum::{
    extract::State,
    http::{Method, Uri},
};
use hub_adapters::{Server, ADAPTERS};
use hub_core::{
    adopt::read,
    config::{effective_name, validate_id, SecretUri},
    plugins::Plugins,
    redact,
    state::{canonical_hash, safe_entry, Choice, Entries, Ledger, Ownership},
};
use hub_secrets::{FileSecretStore, SecretValue};
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;
use toml_edit::{value, Table};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    key: String,
    uri: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Editor {
    id: String,
    transport: String,
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    url: Option<String>,
    auth: Option<String>,
    #[serde(default)]
    bindings: Vec<Binding>,
    harnesses: Vec<HarnessId>,
}

fn visible_id(id: &str) -> Result<(), Error> {
    validate_id(id)?;
    if redact::text(id) != id || id.eq_ignore_ascii_case("node_repl") {
        return Err(Error::InvalidServer);
    }
    Ok(())
}

// Only return typed references. Free-form text redaction treats "env:"
// as a plaintext map, so check the individual identifiers before formatting.
fn reference(key: &str, uri: &str) -> Result<SecretUri, Error> {
    validate_id(key)?;
    let parsed = uri.parse::<SecretUri>()?;
    let safe = |name: &str| redact::text(name) == name;
    let valid = match &parsed {
        SecretUri::Env(name) => safe(name),
        SecretUri::Secret { server, key } => safe(server) && safe(key),
    };
    if !safe(key) || !valid {
        return Err(Error::InvalidServer);
    }
    Ok(parsed)
}

impl Editor {
    fn validate(&self) -> Result<(), Error> {
        visible_id(&self.id)?;
        let entry = match (
            self.transport.as_str(),
            &self.command,
            &self.url,
            &self.auth,
        ) {
            ("stdio", Some(cmd), None, None)
                if !cmd.trim().is_empty()
                    && !cmd.contains('\0')
                    && !self.args.iter().any(|s| s.contains('\0')) =>
            {
                json!({"command":cmd,"args":self.args})
            }
            ("http", None, Some(url), auth)
                if self.args.is_empty()
                    && (auth.is_none()
                        || auth.as_deref() == Some("oauth") && self.bindings.is_empty()) =>
            {
                json!({"url":url})
            }
            _ => return Err(Error::InvalidServer),
        };
        // Check the fields independently too: a user-entered command must
        // never gain the trusted agenthub shim exception in safe_entry.
        if !safe_entry(&entry)
            || self.command.is_some()
                && (!safe_entry(&json!({"args":self.args}))
                    || !safe_entry(&json!({"command":self.command})))
            || redact::json(&entry) != entry
        {
            return Err(Error::InvalidServer);
        }
        let mut seen = BTreeSet::new();
        for binding in &self.bindings {
            reference(&binding.key, &binding.uri)?;
            if !seen.insert(binding.key.to_ascii_lowercase()) {
                return Err(Error::InvalidServer);
            }
        }
        Ok(())
    }

    fn update(&self, table: &mut dyn TableLike, change: &Change, reset: bool, replacing: bool) {
        let changed = |field: &str| reset || change.fields.contains_key(field);
        let http = self.transport == "http";
        let field = if table.contains_key("type") {
            "type"
        } else {
            "transport"
        };
        if reset {
            set(table, field, value(self.transport.as_str()));
        }
        for (field, input) in [
            ("url", &self.url),
            ("command", &self.command),
            ("auth", &self.auth),
        ] {
            if !changed(field) {
                continue;
            }
            if let Some(s) = input {
                set(table, field, value(s.as_str()));
            } else {
                table.remove(field);
            }
        }
        if http && reset {
            table.remove("args");
            table.remove("cwd");
        } else if !http && changed("args") && (!self.args.is_empty() || table.contains_key("args"))
        {
            set(
                table,
                "args",
                value(self.args.iter().map(String::as_str).collect::<Array>()),
            );
        }
        if !replacing && !changed("bindings") {
            return;
        }
        let (key, other) = if http {
            ("secret_headers", "secret_env")
        } else {
            ("secret_env", "secret_headers")
        };
        if reset {
            table.remove(other);
        }
        if self.bindings.is_empty() {
            table.remove(key);
        } else {
            let map = child(table, key);
            let removed: Vec<_> = map
                .iter()
                .filter(|(name, _)| !self.bindings.iter().any(|b| b.key == *name))
                .map(|(name, _)| name.to_owned())
                .collect();
            for key in removed {
                map.remove(&key);
            }
            for b in &self.bindings {
                set(map, &b.key, value(b.uri.as_str()));
            }
        }
    }
}

fn editable(base: &dyn TableLike) -> bool {
    !(base.get("harnesses").is_some_and(Item::is_table_like)
        || [
            "env",
            "headers",
            "http_headers",
            "http_headers_helper",
            "headersHelper",
        ]
        .iter()
        .any(|k| base.contains_key(k))
        || base
            .get("enabled")
            .is_some_and(|v| v.as_bool() == Some(false))
        || base.contains_key("type") && base.contains_key("transport"))
}

fn connection(server: &Server) -> Value {
    let http = server.is_http();
    let field = if http { "secret_headers" } else { "secret_env" };
    let bindings = server
        .get(field)
        .and_then(Item::as_table_like)
        .into_iter()
        .flat_map(|map| map.iter())
        .map(|(key, item)| {
            let uri = reference(key, item.as_str()?).ok()?;
            Some(json!({"key":key,"uri":uri}))
        })
        .collect::<Option<Vec<_>>>();
    let Some(bindings) = bindings else {
        return Value::Null;
    };
    let mut output = if http {
        json!({"url":server.get("url").and_then(Item::as_str)})
    } else {
        let args: Vec<_> = server
            .get("args")
            .and_then(Item::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str())
            .collect();
        json!({"command":server.get("command").and_then(Item::as_str),"args":args})
    };
    if !safe_entry(&output) || !http && !safe_entry(&json!({"args":output["args"]})) {
        return Value::Null;
    }

    output["transport"] = json!(if http { "http" } else { "stdio" });
    output["auth"] = json!(server.get("auth").and_then(Item::as_str));
    let masked = redact::json(&output);
    if masked == output {
        output["bindings"] = json!(bindings);
        output
    } else {
        Value::Null
    }
}

struct Coverage {
    plugins: Plugins,
    entries: Entries,
    owner: Ownership,
}

fn inventory(files: &Configs, paths: &HostPaths) -> Result<Value, Error> {
    let doc = files.mcp.config.document();
    let mut servers = vec![];
    let mut plugins = vec![];
    let mut ledger: Ledger = read(&paths.data_dir().join("state.json"))?
        .map(|bytes| serde_json::from_slice(&bytes))
        .transpose()
        .map_err(|_| Error::InvalidState)?
        .unwrap_or_default();
    let exe = std::env::current_exe()?;
    for &adapter in ADAPTERS {
        plugins.push(if files.enabled.contains(&adapter.id()) {
            let path = adapter.target_path(paths)?;
            let raw = read(&path)?;
            Some(Coverage {
                plugins: Plugins::discover(paths, adapter.id(), raw.as_deref())?,
                entries: adapter.read_target(raw.as_deref())?.entries,
                owner: ledger.targets.remove(&path).unwrap_or_default(),
            })
        } else {
            None
        });
    }
    for (id, item) in doc
        .get("servers")
        .and_then(Item::as_table_like)
        .into_iter()
        .flat_map(|t| t.iter())
    {
        let base = item.as_table_like().ok_or(Error::InvalidServer)?;
        let mut effective = vec![];
        let mut harnesses = vec![];
        for (&adapter, coverage) in ADAPTERS.iter().zip(&plugins) {
            let h = adapter.id();
            let server = Server {
                base,
                overrides: base
                    .get("harnesses")
                    .and_then(|v| v.get(h.name()))
                    .and_then(Item::as_table_like),
            };
            let alias = effective_name(base, id, h.name(), doc)?;
            let targeted =
                alias.is_some() && server.get("enabled").and_then(Item::as_bool) != Some(false);
            if targeted {
                harnesses.push(h);
            }
            let mut alias = alias;
            let state = if !targeted {
                "off"
            } else if let Some(coverage) = coverage {
                let source = alias.ok_or(Error::InvalidServer)?;
                let choice = coverage.owner.choices.get(&source.to_ascii_lowercase());
                if let Some(Choice::Rename(name)) = choice {
                    alias = Some(name)
                }
                if matches!(choice, Some(Choice::Exclude)) {
                    "off"
                } else if adapter.skip_reason(&server).is_some() {
                    "SKIPPED_NO_HEADERS_HELPER"
                } else if connection(&server).is_null() {
                    "redacted"
                } else {
                    let name = alias.unwrap_or(source);
                    let key = coverage
                        .entries
                        .keys()
                        .chain(coverage.owner.keys.keys())
                        .find(|k| k.eq_ignore_ascii_case(name))
                        .map_or(name, String::as_str);
                    let logical = adapter.render_entry(&server)?;
                    let mut emitted = logical.clone();
                    hub_adapters::bind_helpers(adapter, paths, &exe, key, &mut emitted)?;
                    if coverage.plugins.covers(&logical, &emitted) {
                        "COVERED_BY_PLUGIN"
                    } else {
                        "active"
                    }
                }
            } else {
                "disabled"
            };
            effective.push(json!({
                "id": h, "state": state, "alias": alias.map(redact::text),
                "connection": targeted.then(||connection(&server))
            }));
        }
        let data = connection(&Server {
            base,
            overrides: None,
        });
        let can_edit = editable(base) && !data.is_null() && visible_id(id).is_ok();
        servers.push(json!({
            "id": redact::text(id),
            "editable":can_edit,
            "revision":can_edit.then(||revision(id,&data,&harnesses,&files.enabled)),
            "connection": data, "harnesses": harnesses, "effective": effective
        }));
    }
    Ok(json!({"enabled":files.enabled,"servers":servers}))
}

pub(super) async fn list(State(app): State<App>) -> Reply {
    blocking(move || inventory(&Configs::open(&app.paths, false)?, &app.paths)).await
}

// Only hash the same public fields already in this response. Neither file
// contents, comments, nor resolved credentials participate in the revision.
fn revision(
    id: &str,
    connection: &Value,
    harnesses: &[HarnessId],
    enabled: &BTreeSet<HarnessId>,
) -> String {
    canonical_hash(&json!([id, connection, harnesses, enabled]), &[])
}

#[derive(Deserialize)]
pub(super) struct Change {
    id: String,
    revision: Option<String>,
    // Editor denies unknown fields after merging the sparse input. Keeping
    // presence separate distinguishes clearing OAuth with null from omission.
    #[serde(flatten)]
    fields: BTreeMap<String, Value>,
}

impl Change {
    fn merge(
        &self,
        mut current: Value,
        targets: &[HarnessId],
        reset: bool,
    ) -> Result<Editor, Error> {
        if reset {
            current = json!({});
        }
        current["id"] = json!(self.id);
        current["harnesses"] = json!(targets);
        for (key, v) in &self.fields {
            current[key] = v.clone();
        }
        let editor: Editor = serde_json::from_value(current).map_err(|_| Error::InvalidServer)?;
        editor.validate()?;
        Ok(editor)
    }
}

pub(super) async fn change(State(app): State<App>, method: Method, uri: Uri, body: Bytes) -> Reply {
    let input: Change = decode(&body)?;
    if method == Method::DELETE && !input.fields.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let preview = match uri.query() {
        None => false,
        Some("preview") if method != Method::DELETE => true,
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    blocking(move || commit(&app.paths, method, input, preview, BTreeMap::new())).await
}

pub(super) fn commit(
    paths: &HostPaths,
    method: Method,
    change: Change,
    preview: bool,
    mut replacements: BTreeMap<String, SecretValue>,
) -> Result<Value, Error> {
    let id = change.id.as_str();
    visible_id(id)?;
    let mut files = Configs::open(paths, !preview)?;
    paths.check_config_dir()?;
    let doc = files.mcp.config.document();
    let existing = doc.get("servers").and_then(|v| v.get(id));
    if existing.is_some() == (method == Method::POST) {
        return Err(Error::InvalidCollision);
    }
    let mut before = vec![];
    let mut current = Value::Null;
    if let Some(item) = existing {
        let base = item.as_table_like().ok_or(Error::InvalidServer)?;
        current = connection(&Server {
            base,
            overrides: None,
        });
        if !editable(base) || current.is_null() {
            return Err(if change.revision.is_some() {
                Error::ConcurrentWrite
            } else {
                Error::InvalidServer
            });
        }
        for adapter in ADAPTERS {
            let h = adapter.id();
            if effective_name(base, id, h.name(), doc)?.is_some() {
                before.push(h)
            }
        }
        if change.revision.as_deref()
            != Some(revision(id, &current, &before, &files.enabled).as_str())
        {
            return Err(Error::ConcurrentWrite);
        }
    } else if change.revision.is_some() || !change.fields.contains_key("harnesses") {
        return Err(Error::InvalidServer);
    }
    let reset = existing.is_none()
        || change
            .fields
            .get("transport")
            .is_some_and(|v| *v != current["transport"]);
    let mut input = if method == Method::DELETE {
        None
    } else {
        Some(change.merge(current, &before, reset)?)
    };
    let mut draft = BTreeMap::new();
    if let Some(editor) = &mut input {
        let mut requested = BTreeSet::new();
        for binding in &mut editor.bindings {
            let Some(value) = replacements.remove(&binding.key) else {
                continue;
            };
            if !binding.uri.starts_with("secret://")
                || !requested.insert(binding.uri.clone())
                || (editor.transport == "http"
                    && value.expose().iter().any(|b| matches!(b, b'\n' | b'\r')))
            {
                return Err(Error::InvalidServer);
            }
            // A replacement is a new binding. The old runtime and any
            // other destinations sharing its URI continue to use it.
            binding.uri = format!("secret://{id}/r_{}", crate::security::random::<10>()?);
            if draft.insert(binding.uri.clone(), value).is_some() {
                return Err(Error::InvalidCollision);
            }
        }
    }
    if !replacements.is_empty() {
        return Err(Error::InvalidServer);
    }
    let before = before.into_iter().collect();
    files.mcp.config.edit(|doc| {
        let servers = doc
            .entry("servers")
            .or_insert(Item::Table(Table::new()))
            .as_table_like_mut()
            .unwrap();
        if let Some(input) = &input {
            let table = child(servers, id);
            input.update(table, &change, reset, !draft.is_empty());
            if method == Method::POST {
                set(table, "harnesses", targets(&input.harnesses));
            } else if change.fields.contains_key("harnesses") {
                retarget(table, &before, &files.enabled, &input.harnesses);
            }
        } else {
            servers.remove(id);
        }
    })?;
    let output = inventory(&files, paths)?;
    if preview {
        return Ok(output);
    }
    if method == Method::POST
        && !output["servers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| row["id"] == id)
            .flat_map(|row| row["effective"].as_array().into_iter().flatten())
            .any(|target| target["state"] == "active")
    {
        return Err(Error::InvalidServer);
    }
    if draft.is_empty() {
        return files.save(paths);
    }
    publish(paths, &files, &draft, || files.save(paths))
}

fn publish(
    paths: &HostPaths,
    files: &Configs,
    draft: &BTreeMap<String, SecretValue>,
    save: impl FnOnce() -> Result<Value, Error>,
) -> Result<Value, Error> {
    let lock = files.guard.as_ref().ok_or(Error::InvalidState)?;
    let mut store = FileSecretStore::under_lock(paths, lock);
    store.create_many(draft)?;
    let result = save();
    if result.is_err() {
        // A post-rename error can still mean the config landed. Never
        // delete an installed reference, including a harness override.
        store.discard_draft(draft, || {
            let current = Document::load(paths.config_dir(), Kind::Mcp)?;
            let mut keep = BTreeSet::new();
            fn collect(item: &Item, keep: &mut BTreeSet<String>) {
                if let Some(value) = item.as_str().filter(|s| s.starts_with("secret://")) {
                    keep.insert(value.to_owned());
                }
                if let Some(table) = item.as_table_like() {
                    for (_, child) in table.iter() {
                        collect(child, keep);
                    }
                }
            }
            collect(current.config.document().as_item(), &mut keep);
            Ok(keep)
        })?;
    }
    result
}

#[test]
fn r1_block_001_config_conflict_discards_only_unreferenced_fresh_keys() {
    use hub_secrets::SecretStore;
    let home = tempfile::tempdir().unwrap();
    let paths = HostPaths::resolve(&hub_core::HostEnv::isolated(home.path())).unwrap();
    paths.create_config_dir().unwrap();
    let files = Configs::open(&paths, true).unwrap();
    let mut store = FileSecretStore::under_lock(&paths, files.guard.as_ref().unwrap());
    let live = "secret://demo/live";
    store.set(live, SecretValue::new("old").unwrap()).unwrap();
    let draft = |key: &str| {
        (
            format!("secret://demo/{key}"),
            SecretValue::new("draft").unwrap(),
        )
    };
    // Even a late collision must abort the entire insertion.
    assert!(matches!(
        store.create_many(&BTreeMap::from([draft("first"), draft("live")])),
        Err(Error::InvalidCollision)
    ));
    assert_eq!(store.list().unwrap(), [live]);
    let result = publish(
        &paths,
        &files,
        &BTreeMap::from([draft("fresh"), draft("claimed")]),
        || {
            assert_eq!(store.list()?.len(), 3);
            std::fs::write(paths.config_dir().join("mcp.toml"),"schema_version=1\n[servers.other]\ncommand='example'\nsecret_env={VALUE='secret://demo/claimed'}")?;
            files.save(&paths)
        },
    );
    assert!(matches!(result, Err(Error::ConcurrentWrite)));
    assert_eq!(store.list().unwrap(), ["secret://demo/claimed", live]);
    assert!(store.get(live).unwrap().expose() == b"old");
}
