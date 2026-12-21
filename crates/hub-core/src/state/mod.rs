//! Ownership is local to a resolved harness file. Never persist a whole
//! harness document, even temporarily, as a backup.
pub mod applied_snapshot;
pub mod helper;
pub use applied_snapshot::{AppliedSnapshot, RuntimeSpec};
mod store;
use crate::{config::valid_env_name, redact, Error};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};
pub use store::{PreparedJournal, Retention, Store};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HarnessId {
    Claude,
    Codex,
    Antigravity,
}

impl HarnessId {
    pub fn mutable_fields(self) -> &'static [&'static str] {
        match self {
            Self::Claude => &[],
            Self::Codex => &["enabled"],
            Self::Antigravity => &["disabled"],
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
        }
    }
}

pub type Entries = BTreeMap<String, Value>;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owner {
    /// Attest which logical source actually installed a renamed key.
    /// Old choices alone cannot prove that the alias is still in use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias_source: Option<String>,
    pub sha256: String,
    pub last_tx: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    Rename(String),
    Exclude,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ownership {
    // Older ledgers only bound ownership to the resolved file name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<HarnessId>,
    pub keys: BTreeMap<String, Owner>,
    pub choices: BTreeMap<String, Choice>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Ledger {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_artifact: Option<crate::skills::artifact::Artifact>,
    #[serde(default, skip_serializing_if = "crate::skills::State::empty")]
    pub skills: crate::skills::State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_skills: Option<crate::skills::Pending>,
    /// Absent in pre-snapshot ledgers. Once published, never infer a
    /// replacement runtime from potentially lossy harness output.
    #[serde(default)]
    pub snapshot_required: bool,
    /// Backup credentials may have landed before the journal was installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preparing: Option<String>,
    /// No longer eligible for rollback. Resume even if retention changes.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub retiring: BTreeSet<String>,
    pub targets: BTreeMap<PathBuf, Ownership>,
    pub active: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending: Option<Pending>,
}

#[derive(Serialize, Deserialize)]
pub struct Pending {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_backups: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<AppliedSnapshot>,
    pub tx_id: String,
    pub rollback: bool,
    pub path: PathBuf,
    pub after: Ownership,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub require_absent: BTreeSet<String>,
    #[serde(default)]
    pub previous: BTreeMap<String, Option<String>>,
    pub expected: BTreeMap<String, Option<String>>,
}

/// Backup URIs have a different namespace from user-authored SecretUri.
/// Bind each reference to a single transaction, harness and server.
#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BackupSecretUri(String);

impl BackupSecretUri {
    pub fn new(tx: &str, harness: HarnessId, server: &str, key: &str) -> Result<Self, Error> {
        for part in [tx, server, key] {
            crate::config::validate_id(part)?;
        }
        Ok(Self(format!(
            "secret://backup/{tx}/{}/{server}/{key}",
            harness.name()
        )))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    fn matches(&self, tx: &str, harness: HarnessId, server: &str) -> bool {
        let Some((_, key)) = self.0.rsplit_once('/') else {
            return false;
        };
        Self::new(tx, harness, server, key).is_ok_and(|expected| expected.0 == self.0)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Edit {
    pub previous: Option<Value>,
    pub new: Option<Value>,
    /// Reserved for secret://backup/<tx>/<harness>/<server>/<key>.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secret_refs: Vec<BackupSecretUri>,
}

/// A reversible CST edit stores positions and indices only. No free-form
/// text from the harness or comments can be serialized in this metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayoutPiece {
    Token(usize),
    Comment(std::ops::Range<usize>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayoutPosition {
    Field {
        server: usize,
        key: usize,
    },
    Line {
        line: usize,
        column: usize,
    },
    /// New tables, optionally preceded by an inserted LF or CRLF.
    Appended {
        separator: usize,
    },
    /// Legacy combined length. Only read for existing journals.
    Tail,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutEdit {
    pub position: LayoutPosition,
    pub written: usize,
    pub original: Vec<LayoutPiece>,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexLayout {
    pub edits: Vec<LayoutEdit>,
    #[serde(skip)]
    pub restoring: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct FilePatch {
    pub harness: HarnessId,
    pub path: PathBuf,
    pub edits: BTreeMap<String, Edit>,
    pub before: Ownership,
    pub after: Ownership,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_layout: Option<CodexLayout>,
}

fn validate_target(
    path: &std::path::Path,
    harness: HarnessId,
    before: &Ownership,
    after: &Ownership,
) -> Result<(), Error> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
        || [before.harness, after.harness]
            .into_iter()
            .flatten()
            .any(|id| id != harness)
    {
        return Err(Error::InvalidState);
    }
    Ok(())
}

impl FilePatch {
    /// Restoring a missing owner without writing its entry is conditional
    /// on that exact spelling staying absent, even if a case variant exists.
    pub fn required_absences(&self) -> impl Iterator<Item = &String> {
        self.after
            .keys
            .keys()
            .filter(|key| !self.before.keys.contains_key(*key) && !self.edits.contains_key(*key))
    }

    pub fn touched_names(&self) -> BTreeSet<String> {
        touched_names(&self.edits, &self.before, &self.after)
    }
}

// Shared by an admitted inverse and a metadata-only history record.
fn touched_names<E>(
    edits: &BTreeMap<String, E>,
    before: &Ownership,
    after: &Ownership,
) -> BTreeSet<String> {
    edits
        .keys()
        .chain(
            before
                .keys
                .keys()
                .filter(|key| !after.keys.contains_key(*key)),
        )
        .chain(
            before
                .choices
                .keys()
                .chain(after.choices.keys())
                .filter(|k| before.choices.get(*k) != after.choices.get(*k)),
        )
        .map(|name| name.to_ascii_lowercase())
        .collect()
}

#[derive(Serialize, Deserialize)]
pub struct Journal {
    /// An omit transaction can have no surviving postimages. Distinguish
    /// deliberate deletions from a missing digest or an ordinary sync.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub omitted_secrets: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub detached: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detached_skills: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<crate::skills::Change>,
    /// Inverse runtime specs for touched keys only. Unrelated transactions
    /// can be rolled back out of order.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub runtime_before: BTreeMap<String, RuntimeSpec>,
    pub tx_id: String,
    pub created_at: u64,
    pub files: Vec<FilePatch>,
}

impl FilePatch {
    pub fn trusted_previous(&self, key: &str, previous: &Value) -> bool {
        // Generated commands can contain opaque absolute paths. Never
        // extend that exception to lookalikes in an unmanaged preimage.
        let generated = helper::stdio(previous)
            || previous.get("headersHelper").is_some()
            || previous.get("http_headers_helper").is_some();
        (!generated && !has_plain_maps(previous))
            || self.before.keys.get(key).is_some_and(|owner| {
                canonical_hash(previous, self.harness.mutable_fields()) == owner.sha256
            })
    }
}

impl Journal {
    pub fn is_detach(&self) -> bool {
        self.omitted_secrets || !self.detached.is_empty()
    }

    // Detached copies remain a physical endpoint for verification and crash
    // recovery. They cease to be owned as soon as the transaction commits.
    pub fn matches_skill_owner(&self, state: &crate::skills::State, rollback: bool) -> bool {
        self.skills
            .as_ref()
            .is_some_and(|change| match (rollback, self.detached_skills) {
                (true, true) => state.empty(),
                (true, false) => state == &change.after,
                (false, _) => state == &change.before,
            })
    }

    pub fn new(files: Vec<FilePatch>) -> Result<Self, Error> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::InvalidState)?;
        let nonce = getrandom::u64().map_err(|_| Error::InvalidState)?;
        let tx_id = format!("{:020}-{nonce:016x}", now.as_nanos());
        let mut result = Self {
            skills: None,
            omitted_secrets: false,
            detached: BTreeMap::new(),
            detached_skills: false,
            runtime_before: BTreeMap::new(),
            tx_id,
            created_at: now.as_secs(),
            files,
        };
        for patch in &mut result.files {
            for key in patch.edits.keys() {
                if let Some(owner) = patch.after.keys.get_mut(key) {
                    owner.last_tx = result.tx_id.clone();
                }
            }
        }
        Ok(result)
    }

    pub fn validate(&self) -> Result<(), Error> {
        if self.detached_skills
            && self.skills.as_ref().is_none_or(|change| {
                change.after.links.values().flatten().any(|(_, link)| {
                    !matches!(link.tier, crate::skills::linker::Tier::ManagedCopy { .. })
                })
            })
        {
            return Err(Error::InvalidState);
        }
        if self.is_detach() {
            let [file] = self.files.as_slice() else {
                return Err(Error::InvalidState);
            };
            let survivors = self.runtime_before.iter().filter_map(|(key, spec)| {
                (!self.omitted_secrets || !spec.has_secrets()).then_some(key)
            });
            if !file.edits.keys().eq(self.runtime_before.keys())
                || !self.detached.keys().eq(survivors)
                || (self.omitted_secrets && self.detached.len() == file.edits.len())
                || self.detached.values().any(|digest| {
                    digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit())
                })
            {
                return Err(Error::InvalidState);
            }
            for (key, edit) in &file.edits {
                if edit.new.is_some()
                    || !edit.secret_refs.is_empty()
                    || file.after.keys.contains_key(key)
                    || file.before.keys.get(key).is_none_or(|owner| {
                        edit.previous.as_ref().is_none_or(|v| {
                            canonical_hash(v, file.harness.mutable_fields()) != owner.sha256
                        })
                    })
                {
                    return Err(Error::InvalidState);
                }
            }
        }
        if self.skills.is_some() && (!self.files.is_empty() || !self.runtime_before.is_empty()) {
            return Err(Error::InvalidState);
        }
        for (key, spec) in &self.runtime_before {
            crate::config::validate_id(key)?;
            spec.validate()?;
        }
        for file in &self.files {
            validate_target(&file.path, file.harness, &file.before, &file.after)?;
            for (server, edit) in &file.edits {
                // Block accidental serialization on either side, including
                // externally modified managed entries and deletions.
                if edit
                    .secret_refs
                    .iter()
                    .any(|uri| !uri.matches(&self.tx_id, file.harness, server))
                    || edit
                        .previous
                        .as_ref()
                        .is_some_and(|v| !file.trusted_previous(server, v))
                    || edit
                        .previous
                        .iter()
                        .chain(&edit.new)
                        .any(|entry| !safe_entry(entry))
                {
                    return Err(Error::UnsafeJournal);
                }
            }
        }
        Ok(())
    }
}

/// Treat multiline strings as indivisible. Splitting a single argv value
/// into diff lines before masking it can reveal continuation lines.
pub(crate) fn redacted_entry(entry: &Value) -> Value {
    let safe_scalar = |s: &str| {
        !s.contains(['\r', '\n'])
            && !(s.contains("://") && (s.contains('@') || s.contains(char::is_whitespace)))
    };
    let mut copy = redact::json(entry);
    let Some(fields) = copy.as_object_mut() else {
        return redact::MASK.into();
    };
    for (key, value) in fields {
        match key.as_str() {
            "env" | "headers" | "http_headers" => continue,
            "args" if value.is_array() => {
                for arg in value.as_array_mut().unwrap() {
                    if !arg.as_str().is_some_and(safe_scalar) {
                        *arg = redact::MASK.into();
                    }
                }
            }
            "url" | "serverUrl" if entry[key].as_str().is_some_and(redact::public_endpoint) => {}
            "command" | "cwd" if value.as_str().is_some_and(safe_scalar) => {}
            "type" if matches!(value.as_str(), Some("stdio" | "http" | "sse")) => (),
            "timeout" | "timeoutSeconds" | "startup_timeout_sec" | "tool_timeout_sec"
                if value.is_number() => {}
            "auth" if value.as_str() == Some("oauth") => (),
            "enabled" | "disabled" if value.is_boolean() => (),
            _ => *value = redact::MASK.into(),
        }
    }
    copy
}

/// Only explicitly public configuration maps are eligible for persistence.
/// Live harness maps additionally require matching ledger ownership.
fn public_value(key: &str, value: &Value) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    if crate::config::validate_id(key).is_err() {
        return false;
    }
    if text == applied_snapshot::PLACEHOLDER {
        return true;
    }
    // Keyword DSNs and connection strings can carry short credentials
    // even if neither the map key nor the value looks like a token.
    static ASSIGNMENT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"([a-zA-Z0-9_-]+)["']?[ \t]*[=:]"#).unwrap()
    });
    !credential_key(key)
        && !ASSIGNMENT
            .captures_iter(text)
            .any(|assignment| credential_key(&assignment[1]))
        && !text.contains(['\0', '\r', '\n'])
        && !text.starts_with("secret://")
        && !text.starts_with("env://")
        && redact::text(text) == text
}

fn credential_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    [
        "key",
        "auth",
        "token",
        "cookie",
        "secret",
        "pass",
        "credential",
        "session",
        "bearer",
        "signature",
        "private",
        "access",
        "pwd",
    ]
    .iter()
    .any(|s| lower.contains(s))
}

pub fn has_plain_maps(entry: &Value) -> bool {
    ["env", "headers", "http_headers"].iter().any(|field| {
        entry
            .get(field)
            .and_then(Value::as_object)
            .is_some_and(|map| map.values().any(|v| v != applied_snapshot::PLACEHOLDER))
    })
}

fn valid_names(names: &Value) -> bool {
    names
        .as_array()
        .is_some_and(|items| items.iter().all(|v| v.as_str().is_some_and(valid_env_name)))
}

/// New adapter fields must be considered explicitly before persistence.
pub fn safe_entry(entry: &Value) -> bool {
    let Some(obj) = entry.as_object() else {
        return false;
    };
    let wrapper = helper::stdio(entry);
    obj.iter().all(|(k, v)| match k.as_str() {
        "command" | "args" if wrapper => true,
        "headersHelper" => helper::headers(entry, HarnessId::Claude),
        "http_headers_helper" => helper::headers(entry, HarnessId::Codex),
        "env_vars"
            if obj.contains_key("command")
                && !obj.contains_key("url")
                && !obj.contains_key("serverUrl") =>
        {
            valid_names(v)
        }
        "env_http_headers" if obj.contains_key("url") && !obj.contains_key("command") => {
            v.as_object().is_some_and(|headers| {
                headers.iter().all(|(key, name)| {
                    crate::config::validate_id(key).is_ok()
                        && name.as_str().is_some_and(valid_env_name)
                })
            })
        }
        "http_headers_helper_env_vars" if helper::headers(entry, HarnessId::Codex) => {
            valid_names(v)
        }
        "url" | "serverUrl" => v
            .as_str()
            .is_some_and(|s| redact::public_endpoint(s) && redact::safe_inline(s, false)),
        "command" | "cwd" => v.as_str().is_some_and(|s| redact::safe_inline(s, false)),
        "type" => matches!(v.as_str(), Some("stdio" | "http" | "sse")),
        "args" => v.as_array().is_some_and(|args| {
            args.iter()
                .all(|arg| arg.as_str().is_some_and(|s| redact::safe_inline(s, true)))
        }),
        "timeout" | "timeoutSeconds" | "startup_timeout_sec" | "tool_timeout_sec" => v.is_number(),
        "auth" => v.as_str() == Some("oauth"),
        "enabled" | "disabled" => v.is_boolean(),
        "env" | "headers" | "http_headers" => v
            .as_object()
            .is_some_and(|m| m.iter().all(|(k, v)| public_value(k, v))),
        _ => false,
    })
}

pub fn canonical_hash(entry: &Value, mutable: &[&str]) -> String {
    let mut value = entry.clone();
    if let Some(obj) = value.as_object_mut() {
        for key in mutable {
            obj.shift_remove(*key);
        }
    }
    value.sort_all_objects();
    format!("{:x}", Sha256::digest(value.to_string()))
}

#[derive(Serialize, PartialEq, Debug)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Drift {
    RemovedByHarnessApp,
    ModifiedOutsideHub,
}

impl Ownership {
    /// Reconcile the installed source with the saved rename. A legacy ledger
    /// with an unverified alias needs sync before any single-server operation.
    pub fn logical_name<'a>(&'a self, key: &'a str) -> Result<&'a str, Error> {
        let installed = self.keys.get(key).ok_or(Error::InvalidState)?;
        let mut aliases = self
            .choices
            .iter()
            .filter_map(|(name, choice)| match choice {
                Choice::Rename(alias) if alias.eq_ignore_ascii_case(key) => Some(name.as_str()),
                _ => None,
            });
        match (
            installed.alias_source.as_deref(),
            aliases.next(),
            aliases.next(),
        ) {
            (None, None, None) => Ok(key),
            (Some(source), Some(name), None) if source == name => Ok(name),
            _ => Err(Error::UnverifiedOwnership),
        }
    }

    pub fn drift(&self, entries: &Entries, mutable: &[&str]) -> BTreeMap<String, Drift> {
        self.keys
            .iter()
            .filter_map(|(key, owner)| {
                let drift = match entries.get(key) {
                    None => Drift::RemovedByHarnessApp,
                    Some(value) if canonical_hash(value, mutable) != owner.sha256 => {
                        Drift::ModifiedOutsideHub
                    }
                    _ => return None,
                };
                Some((key.clone(), drift))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn native_env_fields_require_matching_transports_and_valid_names() {
        let url = "https://example.invalid/mcp";
        assert!(safe_entry(
            &json!({"command":"runner","env_vars":["FIRST","_2"]})
        ));
        assert!(safe_entry(
            &json!({"url":url,"env_http_headers":{"X-Name":"FIRST"}})
        ));
        for entry in [
            json!({"command":"runner","env_vars":["FIRST","9bad"]}),
            json!({"command":"runner","env_vars":[1]}),
            json!({"command":"runner","env_vars":"FIELD"}),
            json!({"url":url,"env_vars":["FIELD"]}),
            json!({"serverUrl":url,"command":"runner","env_vars":["FIELD"]}),
            json!({"command":"runner","env_http_headers":{"Other":"FIELD"}}),
            json!({"url":url,"env_http_headers":["FIELD"]}),
            json!({"url":url,"env_http_headers":{"bad key":"FIELD"}}),
            json!({"url":url,"env_http_headers":{"Other":"bad-name"}}),
            json!({"url":url,"env_http_headers":{"Other":false}}),
        ] {
            assert!(!safe_entry(&entry));
        }
    }

    #[test]
    fn omit_requires_exactly_the_nonsecret_digests() {
        let mut patch = FilePatch {
            harness: HarnessId::Claude,
            path: std::env::current_dir().unwrap().join("fixture"),
            before: Ownership::default(),
            after: Ownership::default(),
            edits: BTreeMap::new(),
            codex_layout: None,
        };
        let previous = json!({"command":"runner"});
        let digest = canonical_hash(&previous, &[]);
        for key in ["wrapped", "direct"] {
            patch.before.keys.insert(
                key.into(),
                Owner {
                    alias_source: None,
                    sha256: digest.clone(),
                    last_tx: "prior".into(),
                },
            );
            patch.edits.insert(
                key.into(),
                Edit {
                    previous: Some(previous.clone()),
                    new: None,
                    secret_refs: vec![],
                },
            );
        }
        let mut journal = Journal::new(vec![patch]).unwrap();
        journal
            .runtime_before
            .insert("direct".into(), RuntimeSpec::from_entry(&previous).unwrap());
        journal.runtime_before.insert(
            "wrapped".into(),
            RuntimeSpec::from_entry(&json!({
                "command":"runner","secret_env":{"FIRST":"env://FIRST"}
            }))
            .unwrap(),
        );
        journal.detached.insert("direct".into(), digest.clone());
        assert!(journal.validate().is_err());
        journal.omitted_secrets = true;
        journal.validate().unwrap();
        journal.detached.insert("wrapped".into(), digest);
        assert!(journal.validate().is_err());
        journal.detached.clear();
        assert!(journal.validate().is_err());
    }
}
