//! Validated, editable v1 documents. Errors intentionally omit TOML source and values.
use std::{collections::HashSet, str::FromStr};
use toml_edit::{DocumentMut, Item, TableLike};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("invalid TOML")]
    Syntax,
    #[error("expected schema_version = 1")]
    Version,
    #[error("invalid configuration field type")]
    Shape,
    #[error("expected a 1–64 character ASCII identifier (letters, digits, '-' or '_')")]
    Id,
    #[error("duplicate identifier ignoring ASCII case")]
    Collision,
    #[error("invalid secret reference")]
    Secret,
    #[error("unsupported transport or authentication method")]
    Transport,
}

pub fn validate_id(id: &str) -> Result<(), ConfigError> {
    if (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        Ok(())
    } else {
        Err(ConfigError::Id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretUri {
    Secret { server: String, key: String },
    Env(String),
}

impl serde::Serialize for SecretUri {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let uri = match self {
            Self::Secret { server, key } => format!("secret://{server}/{key}"),
            Self::Env(name) => format!("env://{name}"),
        };
        uri.parse::<Self>().map_err(serde::ser::Error::custom)?;
        serializer.serialize_str(&uri)
    }
}

impl<'de> serde::Deserialize<'de> for SecretUri {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        <String as serde::Deserialize>::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

pub(crate) fn valid_env_name(name: &str) -> bool {
    matches!(
        name.as_bytes().first(),
        Some(b'a'..=b'z' | b'A'..=b'Z' | b'_')
    ) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

impl FromStr for SecretUri {
    type Err = ConfigError;
    fn from_str(input: &str) -> Result<Self, ConfigError> {
        if let Some(name) = input.strip_prefix("env://") {
            if valid_env_name(name) {
                return Ok(Self::Env(name.into()));
            }
        }
        if let Some((server, key)) = input
            .strip_prefix("secret://")
            .and_then(|s| s.split_once('/'))
        {
            if validate_id(server).is_ok() && validate_id(key).is_ok() {
                return Ok(Self::Secret {
                    server: server.into(),
                    key: key.into(),
                });
            }
        }
        Err(ConfigError::Secret)
    }
}

#[derive(Clone, Copy)]
pub enum Kind {
    Hub,
    Mcp,
}

pub struct Config {
    kind: Kind,
    doc: DocumentMut,
}

impl Config {
    pub fn parse(kind: Kind, source: &str) -> Result<Self, ConfigError> {
        let doc = source
            .parse::<DocumentMut>()
            .map_err(|_| ConfigError::Syntax)?;
        validate(kind, &doc)?;
        Ok(Self { kind, doc })
    }

    /// Raw input for persistence only. Use crate::redact for display.
    pub fn document(&self) -> &DocumentMut {
        &self.doc
    }

    /// Replace a scalar without losing its surrounding whitespace or comment.
    pub fn set_value(
        &mut self,
        path: &[&str],
        mut value: toml_edit::Value,
    ) -> Result<(), ConfigError> {
        let mut next = self.doc.clone();
        let mut item = next.as_item_mut();
        for key in path {
            item = item.get_mut(*key).ok_or(ConfigError::Shape)?;
        }
        let old = item.as_value_mut().ok_or(ConfigError::Shape)?;
        *value.decor_mut() = old.decor().clone();
        *old = value;
        validate(self.kind, &next)?;
        self.doc = next;
        Ok(())
    }

    /// Commit a CST mutation only after revalidation.
    pub fn edit(&mut self, change: impl FnOnce(&mut DocumentMut)) -> Result<(), ConfigError> {
        let mut next = self.doc.clone();
        change(&mut next);
        validate(self.kind, &next)?;
        self.doc = next;
        Ok(())
    }
}

fn table(item: &Item) -> Result<&dyn TableLike, ConfigError> {
    item.as_table_like().ok_or(ConfigError::Shape)
}

fn register(ids: &mut HashSet<String>, id: &str) -> Result<(), ConfigError> {
    validate_id(id)?;
    if !ids.insert(id.to_ascii_lowercase()) {
        return Err(ConfigError::Collision);
    }
    Ok(())
}

fn validate(kind: Kind, doc: &DocumentMut) -> Result<(), ConfigError> {
    if doc.get("schema_version").and_then(Item::as_integer) != Some(1) {
        return Err(ConfigError::Version);
    }
    let mut ids = HashSet::new();
    match kind {
        Kind::Hub => {
            if let Some(memory) = doc.get("memory") {
                table(memory)?;
            }
            if let Some(skills) = doc.get("skills") {
                for (key, value) in table(skills)?.iter() {
                    match key {
                        "external_sources" => {
                            let mut sources = HashSet::new();
                            for source in value.as_array_of_tables().ok_or(ConfigError::Shape)? {
                                register(
                                    &mut sources,
                                    source
                                        .get("id")
                                        .and_then(Item::as_str)
                                        .ok_or(ConfigError::Id)?,
                                )?;
                            }
                        }
                        "overrides" => {
                            for (id, entry) in table(value)?.iter() {
                                crate::skills::validate_name(id)?;
                                register(&mut ids, id)?;
                                table(entry)?;
                            }
                        }
                        id => {
                            crate::skills::validate_name(id)?;
                            register(&mut ids, id)?;
                            table(value)?;
                        }
                    }
                }
            }
        }
        Kind::Mcp => {
            if let Some(servers) = doc.get("servers") {
                let servers = table(servers)?;
                let mut harnesses = HashSet::new();
                for (id, entry) in servers.iter() {
                    register(&mut ids, id)?;
                    let server = table(entry)?;
                    let http = validate_server(server, false)?;
                    if let Some(overrides) = server.get("harnesses").filter(|v| !v.is_array()) {
                        for (harness, entry) in table(overrides)?.iter() {
                            harnesses.insert(harness);
                            let fields = table(entry)?;
                            if let Some(alias) = fields.get("name") {
                                validate_id(alias.as_str().ok_or(ConfigError::Id)?)?;
                            }
                            validate_server(fields, http)?;
                        }
                    }
                }
                // Only harnesses with overrides can introduce a new collision.
                for harness in harnesses {
                    let mut names = HashSet::new();
                    for (id, entry) in servers.iter() {
                        if let Some(name) = effective_name(table(entry)?, id, harness, doc)? {
                            register(&mut names, name)?;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn listed(item: &Item, harness: &str) -> Result<bool, ConfigError> {
    let mut found = false;
    for name in item.as_array().ok_or(ConfigError::Shape)? {
        found |= name.as_str().ok_or(ConfigError::Shape)? == harness;
    }
    Ok(found)
}

pub fn effective_name<'a>(
    server: &'a dyn TableLike,
    id: &'a str,
    harness: &str,
    doc: &DocumentMut,
) -> Result<Option<&'a str>, ConfigError> {
    let targeting = server.get("harnesses");
    let fields = targeting
        .and_then(Item::as_table_like)
        .and_then(|t| t.get(harness))
        .map(table)
        .transpose()?;
    let allow = targeting
        .filter(|v| v.is_array())
        .or_else(|| doc.get("defaults")?.get("harnesses"));
    if let Some(allow) = allow {
        // A named overlay explicitly targets this harness. Defaults only
        // constrain harnesses for which the server makes no selection.
        if !listed(allow, harness)? && fields.is_none() {
            return Ok(None);
        }
    }
    if let Some(exclude) = server.get("exclude") {
        if listed(exclude, harness)? {
            return Ok(None);
        }
    }
    if let Some(fields) = fields {
        if fields.get("enabled").and_then(Item::as_bool) == Some(false)
            || fields.get("exclude").and_then(Item::as_bool) == Some(true)
        {
            return Ok(None);
        }
        if let Some(name) = fields.get("name") {
            return Ok(Some(name.as_str().ok_or(ConfigError::Id)?));
        }
    }
    Ok(Some(id))
}

/// OAuth is a native harness setting. No credentials are resolved here.
fn validate_server(server: &dyn TableLike, inherited_http: bool) -> Result<bool, ConfigError> {
    if server.contains_key("secret_args") {
        return Err(ConfigError::Shape);
    }
    let http = match server.get("transport").or_else(|| server.get("type")) {
        Some(value) => match value.as_str() {
            Some("http" | "streamable-http" | "streamable_http") => true,
            Some("stdio") => false,
            _ => return Err(ConfigError::Transport),
        },
        None => server.contains_key("url") || inherited_http,
    };
    if let Some(auth) = server.get("auth") {
        if !http || auth.as_str() != Some("oauth") {
            return Err(ConfigError::Transport);
        }
    }
    for field in ["command", "url", "cwd"] {
        if server.get(field).is_some_and(|v| !v.is_str()) {
            return Err(ConfigError::Shape);
        }
    }
    if let Some(args) = server.get("args") {
        if !args
            .as_array()
            .is_some_and(|a| a.iter().all(|v| v.is_str()))
        {
            return Err(ConfigError::Shape);
        }
    }
    for field in [
        "secret_env",
        "secret_headers",
        "env",
        "headers",
        "http_headers",
    ] {
        if let Some(map) = server.get(field) {
            for (_, item) in table(map)?.iter() {
                let value = item.as_str().ok_or(ConfigError::Shape)?;
                if field.starts_with("secret_")
                    || value.starts_with("secret://")
                    || value.starts_with("env://")
                {
                    value.parse::<SecretUri>()?;
                }
            }
        }
    }
    Ok(http)
}

#[cfg(test)]
mod tests;
