//! The applied runtime is independent of the editable configuration. Only
//! selected, validated fields cross this boundary. No credential resolution.
use super::{canonical_hash, safe_entry, Entries, FilePatch, HarnessId, Owner};
use crate::{
    config::{validate_id, SecretUri},
    fs::{CasFileWriter, ProcessLock},
    Error, HostPaths,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub(super) const NAME: &str = "applied-mcp.json";
pub const PLACEHOLDER: &str = "<SET_IN_MCP_CONFIG>";

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RuntimeSpec {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    pub args: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub secret_env: BTreeMap<String, SecretUri>,
    pub secret_headers: BTreeMap<String, SecretUri>,
}

impl RuntimeSpec {
    /// The adapter has already applied targeting, aliases and overlays.
    pub fn from_entry(entry: &Value) -> Result<Self, Error> {
        let mut entry = entry.clone();
        let fields = entry.as_object_mut().ok_or(Error::InvalidServer)?;
        for field in [
            "type",
            "timeout",
            "enabled",
            "disabled",
            "timeoutSeconds",
            "startup_timeout_sec",
            "tool_timeout_sec",
            "auth",
        ] {
            fields.shift_remove(field);
        }
        if let Some(url) = fields.shift_remove("serverUrl") {
            if fields.insert("url".into(), url).is_some() {
                return Err(Error::InvalidServer);
            }
        }
        if let Some(headers) = fields.shift_remove("http_headers") {
            if fields.insert("headers".into(), headers).is_some() {
                return Err(Error::InvalidServer);
            }
        }
        let spec: Self = serde_json::from_value(entry).map_err(|_| Error::InvalidServer)?;
        spec.validate()?;
        Ok(spec)
    }

    /// PR 3 only managed entries with empty or absent env/header maps.
    /// A hash match alone cannot recover references from placeholders.
    pub fn from_legacy(entry: &Value, owner: &Owner, harness: HarnessId) -> Result<Self, Error> {
        if canonical_hash(entry, harness.mutable_fields()) != owner.sha256
            || !safe_entry(entry)
            || ["env", "headers", "http_headers"].iter().any(|field| {
                entry
                    .get(field)
                    .and_then(Value::as_object)
                    .is_some_and(|map| !map.is_empty())
            })
        {
            return Err(Error::InvalidState);
        }
        Self::from_entry(entry)
    }

    pub(super) fn validate(&self) -> Result<(), Error> {
        match (&self.command, &self.url) {
            (Some(command), None)
                if !command.trim().is_empty() && self.secret_headers.is_empty() => {}
            (None, Some(url))
                if (url.starts_with("https://") || url.starts_with("http://"))
                    && self.secret_env.is_empty()
                    && self.args.is_empty()
                    && self.cwd.is_none() => {}
            _ => return Err(Error::InvalidServer),
        }
        for (plain, refs) in [
            (&self.env, &self.secret_env),
            (&self.headers, &self.secret_headers),
        ] {
            if plain.values().any(|v| v == PLACEHOLDER) {
                return Err(Error::InvalidState);
            }
            for key in refs.keys() {
                validate_id(key)?;
                if plain.keys().any(|k| k.eq_ignore_ascii_case(key)) {
                    return Err(Error::InvalidServer);
                }
            }
        }
        let mut value = serde_json::to_value(self).map_err(|_| Error::InvalidServer)?;
        let fields = value.as_object_mut().unwrap();
        fields.shift_remove("secret_env");
        fields.shift_remove("secret_headers");
        if !safe_entry(&value) {
            return Err(Error::UnsafeJournal);
        }
        Ok(())
    }

    pub fn has_secrets(&self) -> bool {
        !self.secret_env.is_empty() || !self.secret_headers.is_empty()
    }
}

/// Keep only placeholders in the native harness until the runtime helpers
/// are installed. Do not emit AgentHub-only fields or URIs as native values.
pub fn placeholder_entry(entry: &mut Value, harness: HarnessId) -> Result<(), Error> {
    let fields = entry.as_object_mut().ok_or(Error::InvalidServer)?;
    let headers = if harness == HarnessId::Codex {
        "http_headers"
    } else {
        "headers"
    };
    for (secret, plain) in [("secret_env", "env"), ("secret_headers", headers)] {
        let Some(bindings) = fields.shift_remove(secret) else {
            continue;
        };
        let values = fields
            .entry(plain)
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
            .ok_or(Error::InvalidServer)?;
        for (key, uri) in bindings.as_object().ok_or(Error::InvalidServer)? {
            uri.as_str()
                .ok_or(Error::InvalidServer)?
                .parse::<SecretUri>()?;
            if values.insert(key.clone(), PLACEHOLDER.into()).is_some() {
                return Err(Error::InvalidServer);
            }
        }
    }
    Ok(())
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppliedSnapshot {
    pub schema_version: u32,
    pub canonical_data_dir: PathBuf,
    pub canonical_config_dir: PathBuf,
    /// Unambiguous IDs shared by all harnesses that use the name.
    pub servers: BTreeMap<String, RuntimeSpec>,
    /// Preserve distinct overlays and independent rollback histories.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub harnesses: BTreeMap<HarnessId, BTreeMap<String, RuntimeSpec>>,
}

impl AppliedSnapshot {
    pub fn empty(paths: &HostPaths) -> Self {
        Self {
            schema_version: 1,
            canonical_data_dir: paths.data_dir().into(),
            canonical_config_dir: paths.config_dir().into(),
            servers: BTreeMap::new(),
            harnesses: BTreeMap::new(),
        }
    }

    pub fn runtime(&self, harness: HarnessId) -> BTreeMap<String, RuntimeSpec> {
        if self.harnesses.is_empty() && harness == HarnessId::Claude {
            return self.servers.clone();
        }
        self.harnesses.get(&harness).cloned().unwrap_or_default()
    }

    pub fn replace_runtime(&mut self, harness: HarnessId, runtime: BTreeMap<String, RuntimeSpec>) {
        if self.harnesses.is_empty() && !self.servers.is_empty() {
            self.harnesses
                .insert(HarnessId::Claude, std::mem::take(&mut self.servers));
        }
        self.harnesses.insert(harness, runtime);
        self.servers = self.common_servers();
    }

    fn common_servers(&self) -> BTreeMap<String, RuntimeSpec> {
        let mut common = BTreeMap::new();
        for runtime in self.harnesses.values() {
            for (id, spec) in runtime {
                if self
                    .harnesses
                    .values()
                    .filter_map(|map| map.get(id))
                    .all(|other| other == spec)
                {
                    common.insert(id.clone(), spec.clone());
                }
            }
        }
        common
    }

    /// Management operations may migrate a missing legacy snapshot. An
    /// existing snapshot must belong to both current management roots.
    pub fn load(paths: &HostPaths, lock: &ProcessLock) -> Result<Option<Self>, Error> {
        let snapshot = Self::read(paths, lock)?;
        if let Some(snapshot) = &snapshot {
            snapshot.validate(paths)?;
        }
        Ok(snapshot)
    }

    /// Launchers use an explicit canonical DataDir, never a default or
    /// fallback. HOME/APPDATA may differ, so check both config boundaries
    /// independently and keep the original metadata and typed bindings.
    pub fn load_for_launch(paths: &HostPaths, lock: &ProcessLock) -> Result<Self, Error> {
        paths.check_launch_dir()?;
        let snapshot = Self::read(paths, lock)?.ok_or(Error::InvalidState)?;
        snapshot.validate_runtime(paths)?;
        paths.check_recorded_config(&snapshot.canonical_config_dir)?;
        Ok(snapshot)
    }

    fn read(paths: &HostPaths, lock: &ProcessLock) -> Result<Option<Self>, Error> {
        paths.check_secret_paths()?;
        lock.read_private(paths, NAME)?
            .map(|bytes| serde_json::from_slice(&bytes).map_err(|_| Error::InvalidState))
            .transpose()
    }

    pub(super) fn validate(&self, paths: &HostPaths) -> Result<(), Error> {
        if self.canonical_config_dir.as_os_str() != paths.config_dir().as_os_str() {
            return Err(Error::InvalidState);
        }
        self.validate_runtime(paths)
    }

    fn validate_runtime(&self, paths: &HostPaths) -> Result<(), Error> {
        if self.schema_version != 1
            || self.canonical_data_dir.as_os_str() != paths.data_dir().as_os_str()
        {
            return Err(Error::InvalidState);
        }
        if !self.harnesses.is_empty() && self.common_servers() != self.servers {
            return Err(Error::InvalidState);
        }
        for (name, spec) in self.servers.iter().chain(self.harnesses.values().flatten()) {
            validate_id(name)?;
            spec.validate()?;
        }
        Ok(())
    }

    pub fn save(&self, paths: &HostPaths, lock: &ProcessLock) -> Result<(), Error> {
        paths.check_secret_paths()?;
        lock.verify(paths)?;
        self.validate(paths)?;
        CasFileWriter::update_data(paths, Path::new(NAME), |_| {
            paths.check_secret_paths()?;
            serde_json::to_vec_pretty(self).map_err(|_| Error::InvalidState)
        })
    }

    /// For pre-snapshot ledgers only, reconstruct owned entries from a
    /// verified live target. Never copy an unmanaged entry or external drift.
    pub fn from_owned(
        paths: &HostPaths,
        entries: &Entries,
        patch: &FilePatch,
    ) -> Result<Self, Error> {
        let mut snapshot = Self::empty(paths);
        let mut runtime = BTreeMap::new();
        for (name, owner) in &patch.before.keys {
            let entry = entries.get(name).ok_or(Error::InvalidState)?;
            runtime.insert(
                name.clone(),
                RuntimeSpec::from_legacy(entry, owner, patch.harness)?,
            );
        }
        snapshot.replace_runtime(patch.harness, runtime);
        Ok(snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{permissions::assert_private_file, HostEnv};
    #[test]
    fn r1_review_recorded_roots_do_not_follow_launch_environment() {
        let home = crate::private_tempdir();
        let paths = HostPaths::resolve(&HostEnv::isolated(home.path())).unwrap();
        let lock = ProcessLock::lock(&paths).unwrap();
        let mut snapshot = AppliedSnapshot::empty(&paths);
        snapshot.servers.insert(
            "demo".into(),
            RuntimeSpec::from_entry(&serde_json::json!({
                "command": "tool", "secret_env": {"KEY": "secret://demo/KEY"}
            }))
            .unwrap(),
        );
        snapshot.save(&paths, &lock).unwrap();
        let file = paths.data_dir().join(NAME);
        assert_private_file(&file).unwrap();
        let other = crate::private_tempdir();
        let launch =
            HostPaths::with_data_dir(&HostEnv::isolated(other.path()), paths.data_dir()).unwrap();
        assert!(AppliedSnapshot::load(&paths, &lock).unwrap().is_some());
        assert!(matches!(
            AppliedSnapshot::load(&launch, &lock),
            Err(Error::InvalidState)
        ));
        assert!(matches!(
            AppliedSnapshot::load_for_launch(&paths, &lock),
            Err(Error::InvalidDataDir)
        ));
        let stored = AppliedSnapshot::load_for_launch(&launch, &lock).unwrap();
        assert!(stored.servers == snapshot.servers);
        assert_eq!(stored.canonical_config_dir, paths.config_dir());
        assert_ne!(stored.canonical_config_dir, launch.config_dir());
        assert_eq!(stored.canonical_data_dir, launch.data_dir());
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, "{}").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        assert!(matches!(
            snapshot.save(&paths, &lock),
            Err(Error::InsecurePermissions)
        ));
        assert!(matches!(
            AppliedSnapshot::load(&paths, &lock),
            Err(Error::InsecurePermissions)
        ));
    }
    #[test]
    fn r1_review_launch_rejects_wrong_data_root_and_both_config_overlaps() {
        let home = crate::private_tempdir();
        let other = crate::private_tempdir();
        let paths = HostPaths::resolve(&HostEnv::isolated(home.path())).unwrap();
        let lock = ProcessLock::lock(&paths).unwrap();
        let launch =
            HostPaths::with_data_dir(&HostEnv::isolated(other.path()), paths.data_dir()).unwrap();
        assert!(matches!(
            AppliedSnapshot::load_for_launch(&launch, &lock),
            Err(Error::InvalidState)
        ));
        let mut snapshot = AppliedSnapshot::empty(&paths);
        let write = |spec: &AppliedSnapshot| {
            CasFileWriter::update_data(&paths, Path::new(NAME), |_| {
                Ok(serde_json::to_vec(spec).unwrap())
            })
            .unwrap();
        };
        snapshot.canonical_data_dir = other.path().to_owned();
        write(&snapshot);
        assert!(matches!(
            AppliedSnapshot::load_for_launch(&launch, &lock),
            Err(Error::InvalidState)
        ));
        snapshot.canonical_data_dir = paths.data_dir().into();
        snapshot.canonical_config_dir = paths.data_dir().into();
        write(&snapshot);
        assert!(matches!(
            AppliedSnapshot::load_for_launch(&launch, &lock),
            Err(Error::UnsafeDataDirOverlap)
        ));
        snapshot.canonical_config_dir = "relative".into();
        write(&snapshot);
        assert!(matches!(
            AppliedSnapshot::load_for_launch(&launch, &lock),
            Err(Error::InvalidState)
        ));

        // Redirect the current config root after resolution. The recorded
        // config remains disjoint and cannot authorize this new overlap.
        AppliedSnapshot::empty(&paths).save(&paths, &lock).unwrap();
        std::fs::create_dir_all(launch.config_dir().parent().unwrap()).unwrap();
        #[cfg(unix)]
        use std::os::unix::fs::symlink as link_dir;
        #[cfg(windows)]
        use std::os::windows::fs::symlink_dir as link_dir;
        link_dir(paths.data_dir(), launch.config_dir()).unwrap();
        assert!(matches!(
            AppliedSnapshot::load_for_launch(&launch, &lock),
            Err(Error::UnsafeDataDirOverlap)
        ));
    }

    #[test]
    fn r1_review_launch_refuses_redirected_files_and_data_aliases() {
        #[cfg(unix)]
        use std::os::unix::fs::{symlink as link_dir, symlink as link_file};
        #[cfg(windows)]
        use std::os::windows::fs::{symlink_dir as link_dir, symlink_file as link_file};
        let home = crate::private_tempdir();
        let env = HostEnv::isolated(home.path());
        let paths = HostPaths::resolve(&env).unwrap();
        let lock = ProcessLock::lock(&paths).unwrap();
        AppliedSnapshot::empty(&paths).save(&paths, &lock).unwrap();
        let alias = home.path().join("alias");
        link_dir(paths.data_dir(), &alias).unwrap();
        let redirected = HostPaths::with_data_dir(&env, &alias).unwrap();
        assert!(matches!(
            AppliedSnapshot::load_for_launch(&redirected, &lock),
            Err(Error::InvalidDataDir)
        ));
        let launch = HostPaths::with_data_dir(&env, paths.data_dir()).unwrap();
        for name in ["secrets.json", NAME] {
            let file = paths.data_dir().join(name);
            let dest = home.path().join("outside");
            if name == NAME {
                std::fs::rename(&file, &dest).unwrap();
            }
            link_file(&dest, &file).unwrap();
            assert!(matches!(
                AppliedSnapshot::load_for_launch(&launch, &lock),
                Err(Error::UnsafeDataDirOverlap)
            ));
            std::fs::remove_file(file).unwrap();
        }
    }

    #[test]
    fn r1_review_legacy_reconstruction_requires_exact_map_free_entry() {
        use serde_json::json;
        let entry = json!({"command":"tool"});
        let mut owner = Owner {
            sha256: canonical_hash(&entry, &[]),
            last_tx: "legacy".into(),
        };
        assert!(RuntimeSpec::from_legacy(&entry, &owner, HarnessId::Claude).is_ok());
        assert!(
            RuntimeSpec::from_legacy(&json!({"command":"changed"}), &owner, HarnessId::Claude)
                .is_err()
        );
        for entry in [
            json!({"command":"tool","env":{"KEY":PLACEHOLDER}}),
            json!({"command":"tool","env":{"MODE":"test"}}),
            json!({"url":"https://example.invalid","headers":{"X":PLACEHOLDER}}),
        ] {
            owner.sha256 = canonical_hash(&entry, &[]);
            assert!(RuntimeSpec::from_legacy(&entry, &owner, HarnessId::Claude).is_err());
        }
    }

    #[test]
    fn rejects_untagged_credentials_and_unknown_runtime_fields() {
        use serde_json::json;
        for entry in [
            json!({"command":"tool","secret_env":{"X":"SYNTHETIC"}}),
            json!({"command":"tool","env":{"API_KEY":"SYNTHETIC"}}),
            json!({"command":"tool","env":{"DSN":"host=db password=SYNTHETIC"}}),
            json!({"url":"https://example.invalid","headers":{"X":"host=db;Pwd = SYNTHETIC"}}),
            json!({"command":"tool","env":{"KEY":PLACEHOLDER}}),
            json!({"command":"tool","args":["--token","SYNTHETIC"]}),
            json!({"url":"https://example.invalid","headers":{"Authorization":"SYNTHETIC"}}),
            json!({"url":"https://example.invalid?key=SYNTHETIC"}),
            json!({"command":"tool","extra":"SYNTHETIC"}),
        ] {
            assert!(RuntimeSpec::from_entry(&entry).is_err());
        }
    }
}
