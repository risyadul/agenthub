//! First-run import. Never expose the raw inventory through a preview or a
//! serializer. Only validated projections and secret references enter TOML.
pub mod skills;

use crate::{
    config::{validate_id, Config, Kind},
    fs::CasFileWriter,
    plugins::Plugins,
    redact,
    state::{applied_snapshot::PLACEHOLDER, helper, safe_entry, Entries, HarnessId},
    Error,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use toml_edit::{value, Array, Item, Table};

pub fn read(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    use crate::skills::pinned::{leaf, Dir};
    crate::skills::direct(path)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    let parent = Dir::parent(path)?;
    let name = leaf(path)?;
    let entry = parent.entry(name)?;
    if entry.kind != crate::skills::pinned::Kind::File {
        return Err(Error::InvalidDestination);
    }
    Ok(Some(parent.read_bounded(name, entry, 16 * 1024 * 1024)?))
}

pub struct Document {
    path: PathBuf,
    original: Option<Vec<u8>>,
    pub config: Config,
}

impl Document {
    pub fn load(dir: &Path, kind: Kind) -> Result<Self, Error> {
        let path = dir.join(match kind {
            Kind::Hub => "hub.toml",
            Kind::Mcp => "mcp.toml",
        });
        let original = read(&path)?;
        let text = std::str::from_utf8(original.as_deref().unwrap_or(b"schema_version = 1\n"))
            .map_err(|_| Error::UnsupportedTargetShape)?;
        Ok(Self {
            path,
            config: Config::parse(kind, text)?,
            original,
        })
    }
    pub fn verify(&self) -> Result<(), Error> {
        if read(&self.path)? != self.original {
            return Err(Error::ConcurrentWrite);
        }
        Ok(())
    }
    pub fn save(&self) -> Result<(), Error> {
        let output = self.config.document().to_string().into_bytes();
        if self.original.as_ref() == Some(&output) {
            return self.verify();
        }
        CasFileWriter::default().update(&self.path, |live| {
            crate::skills::direct(&self.path)?;
            if live != self.original.as_deref() {
                return Err(Error::ConcurrentWrite);
            }
            Ok(output.clone())
        })
    }
}

const ALL: [HarnessId; 3] = [HarnessId::Claude, HarnessId::Codex, HarnessId::Antigravity];
pub fn enabled(hub: &mut Config, mcp: &Config) -> Result<BTreeSet<HarnessId>, Error> {
    if hub.document().get("enabled_harnesses").is_none() {
        // Sync defaults to Claude on an existing installation. Widening
        // it would silently expand the targets of unrelated staged entries.
        if mcp.document().get("servers").is_some() || hub.document().get("skills").is_some() {
            return Ok(BTreeSet::from([HarnessId::Claude]));
        }
        hub.edit(|doc| doc["enabled_harnesses"] = names(ALL))?;
    }
    hub.document()["enabled_harnesses"]
        .as_array()
        .ok_or(Error::InvalidServer)?
        .iter()
        .map(|item| {
            ALL.into_iter()
                .find(|id| Some(id.name()) == item.as_str())
                .ok_or(Error::InvalidServer)
        })
        .collect()
}
fn names(ids: impl IntoIterator<Item = HarnessId>) -> Item {
    value(ids.into_iter().map(HarnessId::name).collect::<Array>())
}

/// Private evidence for one review. Only a random, session-local lookup ID
/// is sent to the browser. Frame each input so concatenation is unambiguous.
#[derive(Default, PartialEq, Eq, Clone)]
pub struct Review([u8; 32]);
impl Review {
    pub fn observe(&mut self, input: &[u8]) {
        use sha2::{Digest, Sha256};
        self.0 = Sha256::new()
            .chain_update(self.0)
            .chain_update(input)
            .finalize()
            .into();
    }

    pub fn observe_skills(&mut self, skill: &Review) {
        self.observe(&skill.0)
    }
    pub fn document(&mut self, doc: &Document) {
        self.observe(&[doc.original.is_some() as u8]);
        self.observe(doc.original.as_deref().unwrap_or_default());
    }
}

#[derive(serde::Serialize, Default)]
pub struct Preview {
    #[serde(skip)]
    pub review: Review,
    pub servers: BTreeMap<String, Vec<Discovery>>,
    pub skills: Vec<skills::Group>,
    pub dangling: BTreeSet<(&'static str, String)>,
    pub rotate: bool,
}

#[derive(serde::Serialize)]
pub struct Discovery {
    pub harness: HarnessId,
    pub status: &'static str,
    pub bindings: Vec<String>,
    pub http: bool,
}

#[derive(Default)]
pub struct Import {
    pub discoveries: BTreeMap<String, Vec<Discovery>>,
    groups: BTreeMap<String, BTreeMap<HarnessId, Table>>,
    credentials: BTreeMap<String, String>,
    pub notices: Vec<String>,
    pub recommend_rotation: bool,
}

const QUARANTINE: &str = concat!(
    "QUARANTINED. Left unmanaged. ",
    "Migrate inline URL or argument credentials to env or headers before adopting."
);
const UNSUPPORTED: &str = "Unsupported entry. Left unmanaged.";

impl Import {
    pub fn scan(
        &mut self,
        id: HarnessId,
        entries: &Entries,
        plugins: &Plugins,
        app_managed: impl Fn(&str, &Value) -> bool,
    ) {
        for (name, entry) in entries {
            let notice = if name.eq_ignore_ascii_case("node_repl") || app_managed(name, entry) {
                "AppManaged. Skipped."
            } else if validate_id(name).is_err() || redact::text(name) != *name {
                self.notices
                    .push(format!("{} skipped an unsupported server name", id.name()));
                continue;
            } else if plugins.contains(entry) {
                "COVERED_BY_PLUGIN. Left unmanaged."
            } else {
                match project(id, name, entry, &self.credentials) {
                    Ok((table, secrets)) => {
                        self.credentials.extend(secrets);
                        self.groups
                            .entry(name.clone())
                            .or_default()
                            .insert(id, table);
                        "Adopt"
                    }
                    Err(reason) => reason,
                }
            };
            let bindings = self
                .groups
                .get(name)
                .and_then(|group| group.get(&id))
                .and_then(|table| {
                    table
                        .get("secret_env")
                        .or_else(|| table.get("secret_headers"))
                })
                .and_then(Item::as_table)
                .into_iter()
                .flat_map(|table| table.iter())
                .map(|(key, _)| key.to_owned())
                .collect();
            let status = if notice == "Adopt" {
                "adopt"
            } else if notice == QUARANTINE {
                "quarantined"
            } else if notice.starts_with("AppManaged") {
                "locked"
            } else if notice.starts_with("COVERED") {
                "plugin"
            } else if notice.starts_with("SKIPPED") {
                "skip_headers"
            } else {
                "unsupported"
            };
            self.discoveries
                .entry(redact::text(name))
                .or_default()
                .push(Discovery {
                    harness: id,
                    status,
                    bindings,
                    http: entry
                        .get("url")
                        .or_else(|| entry.get("serverUrl"))
                        .is_some(),
                });
            self.recommend_rotation |= notice == QUARANTINE || crate::state::has_plain_maps(entry);
            self.notices
                .push(format!("{} {} {notice}", id.name(), redact::text(name)));
        }
    }

    /// Select whole exact-name groups without broadening their harnesses.
    pub fn select(&mut self, selected: &BTreeSet<String>) -> Result<(), Error> {
        if !selected.iter().all(|name| self.groups.contains_key(name)) {
            return Err(Error::InvalidCollision);
        }
        self.groups.retain(|name, _| selected.contains(name));
        self.credentials.retain(|uri, _| {
            uri.strip_prefix("secret://")
                .and_then(|s| s.split_once('/'))
                .is_some_and(|(id, _)| selected.contains(id))
        });
        Ok(())
    }

    pub fn names_for(&self, id: HarnessId) -> impl Iterator<Item = &String> {
        self.groups
            .iter()
            .filter(move |(_, g)| g.contains_key(&id))
            .map(|(k, _)| k)
    }
    pub fn into_credentials(self) -> BTreeMap<String, String> {
        self.credentials
    }
    pub fn merge(&self, config: &mut Config) -> Result<(), Error> {
        if self.groups.is_empty() {
            return Ok(());
        }
        if config
            .document()
            .get("servers")
            .is_some_and(|s| !s.is_table())
        {
            return Err(Error::InvalidServer);
        }
        if config
            .document()
            .get("servers")
            .and_then(Item::as_table)
            .is_some_and(|t| t.iter().any(|(key, _)| self.groups.contains_key(key)))
        {
            return Err(Error::InvalidCollision);
        }
        config.edit(|doc| {
            let servers = doc.entry("servers").or_insert(Item::Table(Table::new()));
            for (name, group) in &self.groups {
                let mut base;
                if let Some(shared) = shared_fields(group) {
                    base = shared;
                    base["harnesses"] = names(group.keys().copied());
                } else {
                    // Use complete overlays so an absent map can never inherit
                    // another harness's credentials or command.
                    base = Table::new();
                    base["exclude"] = names(ALL.into_iter().filter(|id| !group.contains_key(id)));
                    let mut overlays = Table::new();
                    for (id, fields) in group {
                        overlays[id.name()] = Item::Table(fields.clone());
                    }
                    base["harnesses"] = Item::Table(overlays);
                }
                servers[name] = Item::Table(base);
            }
        })?;
        Ok(())
    }
}

// Only Codex emits an explicit OAuth field. When this is the only
// difference, its presence or absence determines the shared projection.
fn shared_fields(group: &BTreeMap<HarnessId, Table>) -> Option<Table> {
    let codex = group.get(&HarnessId::Codex);
    let base = codex.or_else(|| group.values().next())?;
    let implicit_auth = codex.is_some()
        && base.contains_key("url")
        && !base.contains_key("auth")
        && !base.contains_key("secret_headers");
    let expected = base.to_string();
    for fields in group.values() {
        let mut projected = fields.clone();
        if implicit_auth {
            projected.remove("auth");
        }
        if projected.to_string() != expected {
            return None;
        }
    }
    Some(base.clone())
}

type Projection = (Table, BTreeMap<String, String>);
fn project(
    id: HarnessId,
    name: &str,
    entry: &Value,
    active: &BTreeMap<String, String>,
) -> Result<Projection, &'static str> {
    if helper::stdio(entry) {
        return Err(UNSUPPORTED);
    }
    let mut public = entry.clone();
    let fields = public.as_object_mut().ok_or(UNSUPPORTED)?;
    let mut maps = Vec::new();
    for key in ["env", "headers", "http_headers"] {
        if let Some(map) = fields.shift_remove(key) {
            let map = map.as_object().ok_or(UNSUPPORTED)?;
            if !map.is_empty() {
                maps.push((key, map.clone()))
            }
        }
    }
    if !safe_entry(&public) {
        return Err(QUARANTINE);
    }
    let mut table = Table::new();
    let mut secrets = BTreeMap::new();
    let remote = public.get("url").or_else(|| public.get("serverUrl"));
    if remote.is_some() == public.get("command").is_some()
        || public.get("url").is_some() && public.get("serverUrl").is_some()
        || public
            .get("type")
            .is_some_and(|t| t != if remote.is_some() { "http" } else { "stdio" })
        || remote.is_some() && (public.get("args").is_some() || public.get("cwd").is_some())
        || remote.is_none() && public.get("auth").is_some()
        || maps.len() > 1
    {
        return Err(UNSUPPORTED);
    }
    for (key, v) in public.as_object().unwrap() {
        match key.as_str() {
            "type" | "auth" => (),
            "command" | "cwd" | "url" | "serverUrl" => {
                let s = v
                    .as_str()
                    .filter(|s| !s.trim().is_empty() && !s.contains('\0'))
                    .ok_or(UNSUPPORTED)?;
                table[if key == "serverUrl" { "url" } else { key }] = value(s);
            }
            "args" => {
                let args = v.as_array().ok_or(UNSUPPORTED)?;
                if args
                    .iter()
                    .any(|a| a.as_str().is_none_or(|s| s.contains('\0')))
                {
                    return Err(UNSUPPORTED);
                }
                if !args.is_empty() {
                    table["args"] = value(args.iter().filter_map(Value::as_str).collect::<Array>());
                }
            }
            "timeout" if id == HarnessId::Claude => {
                let ms = v
                    .as_i64()
                    .filter(|n| *n > 0 && n % 1000 == 0)
                    .ok_or(UNSUPPORTED)?;
                table["timeout_sec"] = value(ms / 1000);
            }
            "timeoutSeconds" if id == HarnessId::Antigravity => {
                table["timeout_sec"] = value(
                    v.as_i64()
                        .filter(|n| *n > 0 || *n == -1)
                        .ok_or(UNSUPPORTED)?,
                );
            }
            "startup_timeout_sec" | "tool_timeout_sec" if id == HarnessId::Codex => {
                table[key] = value(v.as_i64().filter(|n| *n > 0).ok_or(UNSUPPORTED)?);
            }
            k if id.mutable_fields().contains(&k) => (),
            _ => return Err(UNSUPPORTED),
        }
    }
    if remote.is_some()
        && (public.get("auth").is_some() || (id != HarnessId::Codex && maps.is_empty()))
    {
        table["auth"] = value("oauth");
    }
    for (field, map) in maps {
        let env = field == "env";
        if env == remote.is_some() {
            return Err(UNSUPPORTED);
        }
        if !env && id == HarnessId::Antigravity {
            return Err("SKIPPED_NO_HEADERS_HELPER. Left unmanaged. Migrate to native OAuth.");
        }
        let mut refs = Table::new();
        for (key, v) in map {
            let literal = v
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && *s != PLACEHOLDER
                        && !s.contains('\0')
                        && (env || !s.contains(['\r', '\n']))
                })
                .ok_or(UNSUPPORTED)?;
            if validate_id(&key).is_err() || redact::text(&key) != key {
                return Err(UNSUPPORTED);
            }
            let mut uri = format!("secret://{name}/{key}");
            if active.get(&uri).is_some_and(|s| s != literal) {
                let scoped = format!("{}_{key}", id.name());
                validate_id(&scoped).map_err(|_| UNSUPPORTED)?;
                uri = format!("secret://{name}/{scoped}");
            }
            if active.get(&uri).is_some_and(|s| s != literal) || secrets.contains_key(&uri) {
                return Err(UNSUPPORTED);
            }
            secrets.insert(uri.clone(), literal.to_owned());
            refs[&key] = value(uri);
        }
        table[if env { "secret_env" } else { "secret_headers" }] = Item::Table(refs);
    }
    Ok((table, secrets))
}
