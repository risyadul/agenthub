use hub_core::{
    config::{effective_name, Config},
    fs::{CasFileWriter, ProcessLock},
    planner::{self, Plan, Resolution, Target},
    state::{Entries, FilePatch, Ownership},
    Error, HostPaths,
};
pub use hub_core::{planner::ReloadRequirement, state::HarnessId};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};
use toml_edit::{Item, TableLike};

pub type Version = (u32, u32, u32);
pub struct AdapterCapabilities {
    pub min_versions: &'static [(&'static str, Version)],
    pub app_mutable_subfields: &'static [&'static str],
    pub reload_requirement: ReloadRequirement,
}

impl AdapterCapabilities {
    pub fn minimum_version(&self, entries: &Entries) -> Option<Version> {
        self.min_versions
            .iter()
            .filter(|(field, _)| entries.values().any(|v| v.get(*field).is_some()))
            .map(|(_, version)| *version)
            .max()
    }
}

pub trait VersionProbe {
    fn probe(&self, binary: &Path) -> Result<Version, Error>;
}

pub struct CommandProbe;
impl VersionProbe for CommandProbe {
    fn probe(&self, binary: &Path) -> Result<Version, Error> {
        let output = Command::new(binary).arg("--version").output()?;
        if !output.status.success() {
            return Err(Error::UnsupportedVersion);
        }
        String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .find_map(|word| {
                let mut parts = word.trim_start_matches('v').split('.');
                let version = (
                    parts.next()?.parse().ok()?,
                    parts.next()?.parse().ok()?,
                    parts.next()?.parse().ok()?,
                );
                parts.next().is_none().then_some(version)
            })
            .ok_or(Error::UnsupportedVersion)
    }
}

#[derive(Clone, Copy)]
pub struct DetectedVersion {
    pub version: Version,
    pub mtime: SystemTime,
}
#[derive(Default)]
pub struct VersionCache(BTreeMap<PathBuf, DetectedVersion>);
impl VersionCache {
    pub fn detect(
        &mut self,
        binary: &Path,
        probe: &dyn VersionProbe,
    ) -> Result<DetectedVersion, Error> {
        let mtime = fs::metadata(binary)?.modified()?;
        if let Some(hit) = self.0.get(binary).filter(|v| v.mtime == mtime) {
            return Ok(*hit);
        }
        let detected = DetectedVersion {
            mtime,
            version: probe.probe(binary)?,
        };
        self.0.insert(binary.into(), detected);
        Ok(detected)
    }
}

/// A validated v1 server and the selected harness overlay.
pub struct Server<'a> {
    pub base: &'a dyn TableLike,
    pub overrides: Option<&'a dyn TableLike>,
}
impl Server<'_> {
    pub fn get(&self, key: &str) -> Option<&Item> {
        self.overrides
            .and_then(|t| t.get(key))
            .or_else(|| self.base.get(key))
    }
    pub fn is_http(&self) -> bool {
        let transport = |table: &dyn toml_edit::TableLike| {
            table
                .get("transport")
                .or_else(|| table.get("type"))
                .and_then(Item::as_str)
                .map(|s| s != "stdio")
        };
        self.overrides
            .and_then(transport)
            .or_else(|| transport(self.base))
            .unwrap_or_else(|| self.get("url").is_some())
    }
    pub fn required(&self, key: &str) -> Result<&str, Error> {
        self.get(key)
            .and_then(Item::as_str)
            .filter(|v| !v.trim().is_empty())
            .ok_or(Error::InvalidServer)
    }
    pub fn http_url(&self) -> Result<&str, Error> {
        let url = self.required("url")?;
        if !url.starts_with("https://") && !url.starts_with("http://") {
            return Err(Error::InvalidServer);
        }
        Ok(url)
    }
    pub fn timeout_seconds(&self) -> Option<&Item> {
        [
            "timeout_sec",
            "timeout_seconds",
            "startup_timeout_sec",
            "timeout",
        ]
        .iter()
        .find_map(|key| self.get(key))
    }
}

/// Only profile names and server keys leave the parsed document. None
/// denotes a profile whose server map could not be inspected.
pub type ProfileKeys = BTreeMap<String, Option<Vec<String>>>;

pub struct TargetRead {
    pub entries: Entries,
    pub profiles: ProfileKeys,
    /// A required file-format migration which does not alter ownership.
    pub rewrite_notice: Option<&'static str>,
}

pub trait HarnessAdapter {
    fn skill_directory(&self) -> &'static str;
    fn skill_policy(
        &self,
        skill: &hub_core::planner::skills::Skill,
        fields: &mut std::collections::BTreeSet<hub_core::skills::policies::Field>,
        notices: &mut Vec<String>,
    );

    fn id(&self) -> HarnessId;
    fn capabilities(&self) -> AdapterCapabilities;
    fn headers_helper(&self) -> Option<&'static str> {
        None
    }
    fn binary(&self) -> &'static str;
    fn is_app_managed_mcp(&self, _id: &str, _entry: &Value) -> bool {
        false
    }
    /// Resolve only the primary destination, independently of migration
    /// links or other conditions specific to an enabled harness.
    fn canonical_target_path(&self, paths: &HostPaths) -> Result<PathBuf, Error>;
    fn validate_links(&self, _paths: &HostPaths, _target: &Path) -> Result<(), Error> {
        Ok(())
    }
    fn target_path(&self, paths: &HostPaths) -> Result<PathBuf, Error> {
        let target = self.canonical_target_path(paths)?;
        for other in crate::ADAPTERS {
            if self.id() != other.id() && other.canonical_target_path(paths)? == target {
                return Err(Error::InvalidDestination);
            }
        }
        self.validate_links(paths, &target)?;
        Ok(target)
    }
    fn warnings(
        &self,
        _paths: &HostPaths,
        _profiles: &ProfileKeys,
        _managed: &Ownership,
    ) -> Result<Vec<String>, Error> {
        Ok(vec![])
    }
    fn read_snapshot(&self, raw: Option<&[u8]>) -> Result<(Entries, ProfileKeys), Error> {
        Ok((self.read_entries(raw)?, ProfileKeys::new()))
    }
    fn read_entries(&self, raw: Option<&[u8]>) -> Result<Entries, Error>;
    fn read_target(&self, raw: Option<&[u8]>) -> Result<TargetRead, Error> {
        let (entries, profiles) = self.read_snapshot(raw)?;
        Ok(TargetRead {
            entries,
            profiles,
            rewrite_notice: None,
        })
    }
    fn read_with_notices(
        &self,
        raw: Option<&[u8]>,
        notices: &mut Vec<String>,
    ) -> Result<Entries, Error> {
        let read = self.read_target(raw)?;
        if let Some(notice) = read.rewrite_notice {
            notices.push(notice.into());
        }
        Ok(read.entries)
    }
    fn validate_target_shape(&self, raw: &[u8]) -> Result<(), Error> {
        self.read_entries(Some(raw)).map(drop)
    }
    fn render_entry(&self, server: &Server<'_>) -> Result<Value, Error>;
    /// Validate a forward edit and attach any safe inverse metadata before journaling.
    fn prepare_patch(&self, raw: Option<&[u8]>, patch: &mut FilePatch) -> Result<(), Error> {
        self.render_patch(raw, patch).map(drop)
    }
    fn render_patch(&self, raw: Option<&[u8]>, patch: &FilePatch) -> Result<Vec<u8>, Error>;
    fn canonical_hash(&self, entry: &Value) -> String {
        hub_core::state::canonical_hash(entry, self.capabilities().app_mutable_subfields)
    }
    fn detect_version(
        &self,
        cache: &mut VersionCache,
        probe: &dyn VersionProbe,
    ) -> Result<Option<DetectedVersion>, Error> {
        let Some(path) = env::var_os("PATH") else {
            return Ok(None);
        };
        let binary = format!("{}{}", self.binary(), env::consts::EXE_SUFFIX);
        env::split_paths(&path)
            .filter(|p| p.is_absolute())
            .map(|p| p.join(&binary))
            .find(|p| p.is_file())
            .map(|p| cache.detect(&p, probe))
            .transpose()
    }
    fn check_version(&self, version: DetectedVersion, entries: &Entries) -> Result<(), Error> {
        if self
            .capabilities()
            .minimum_version(entries)
            .is_some_and(|min| version.version < min)
        {
            return Err(Error::UnsupportedVersion);
        }
        Ok(())
    }
    fn desired(&self, config: &Config) -> Result<Entries, Error> {
        self.desired_with_notices(config, &mut Vec::new())
    }
    fn skip_reason(&self, _server: &Server<'_>) -> Option<&'static str> {
        None
    }
    fn desired_with_notices(
        &self,
        config: &Config,
        notices: &mut Vec<String>,
    ) -> Result<Entries, Error> {
        let doc = config.document();
        let mut entries = Entries::new();
        let harness = self.id().name();
        if let Some(servers) = doc.get("servers").and_then(Item::as_table_like) {
            for (id, item) in servers.iter() {
                let base = item.as_table_like().ok_or(Error::InvalidServer)?;
                let Some(name) = effective_name(base, id, harness, doc)? else {
                    continue;
                };
                let overrides = base
                    .get("harnesses")
                    .and_then(|v| v.get(harness))
                    .and_then(Item::as_table_like);
                let server = Server { base, overrides };
                if server.get("enabled").and_then(Item::as_bool) == Some(false) {
                    continue;
                }
                if let Some(reason) = self.skip_reason(&server) {
                    notices.push(format!("{} {reason}", hub_core::redact::text(name)));
                    continue;
                }
                entries.insert(name.into(), self.render_entry(&server)?);
            }
        }
        Ok(entries)
    }
    fn target<'a>(
        &self,
        path: PathBuf,
        entries: &'a Entries,
        ownership: &'a Ownership,
    ) -> Target<'a> {
        let caps = self.capabilities();
        Target {
            harness: self.id(),
            path,
            mutable: caps.app_mutable_subfields,
            entries,
            ownership,
            reload: caps.reload_requirement,
        }
    }
    fn plan(
        &self,
        path: PathBuf,
        entries: &Entries,
        ownership: &Ownership,
        desired: Entries,
        choices: &BTreeMap<String, Resolution>,
    ) -> Result<Plan, Error> {
        let plan = self
            .target(path, entries, ownership)
            .sync(desired, choices)?;
        self.check_managed(&plan.patch)?;
        Ok(plan)
    }
    fn check_managed(&self, patch: &FilePatch) -> Result<(), Error> {
        for (id, edit) in &patch.edits {
            if edit
                .previous
                .iter()
                .chain(&edit.new)
                .any(|entry| self.is_app_managed_mcp(id, entry))
            {
                return Err(Error::InvalidCollision);
            }
        }
        Ok(())
    }
    fn diff(&self, entries: &Entries, patch: &FilePatch) -> Result<String, Error> {
        let after = planner::patched(
            entries.clone(),
            patch,
            self.capabilities().app_mutable_subfields,
        )?;
        Ok(planner::DisplayNames::new(entries, patch, &[]).json_diff(
            entries,
            &after,
            self.id().name(),
        ))
    }

    fn check_absence(
        &self,
        paths: &HostPaths,
        path: &Path,
        absent: &std::collections::BTreeSet<String>,
    ) -> Result<(), Error> {
        if absent.is_empty() {
            return Ok(());
        }
        CasFileWriter::check(path, |raw| {
            if self.target_path(paths)? != path {
                return Err(Error::PathChanged);
            }
            let entries = self.read_entries(raw)?;
            if absent.iter().any(|key| entries.contains_key(key)) {
                return Err(Error::ConcurrentWrite);
            }
            Ok(())
        })
    }

    /// The same CAS path installs forward and inverse semantic patches.
    fn apply(&self, paths: &HostPaths, lock: &ProcessLock, patch: &FilePatch) -> Result<(), Error> {
        self.apply_with_rewrite(paths, lock, patch, false)
    }
    fn apply_with_rewrite(
        &self,
        paths: &HostPaths,
        _lock: &ProcessLock,
        patch: &FilePatch,
        rewrite: bool,
    ) -> Result<(), Error> {
        self.check_managed(patch)?;
        if patch.harness != self.id() || self.target_path(paths)? != patch.path {
            return Err(Error::PathChanged);
        }
        // Taking ownership of an identical entry still needs a live CAS
        // check. Only ledger-only changes can skip the harness entirely.
        if patch.edits.values().any(|edit| {
            // A backed-up takeover needs the untouched live preimage for
            // CAS. Only its placeholder copy can pass journal validation.
            (edit.secret_refs.is_empty()
                && edit
                    .previous
                    .as_ref()
                    .is_some_and(|v| !hub_core::state::safe_entry(v)))
                || edit
                    .new
                    .as_ref()
                    .is_some_and(|v| !hub_core::state::safe_entry(v))
        }) {
            return Err(Error::UnsafeJournal);
        }
        let ledger_only = patch
            .edits
            .values()
            .all(|edit| edit.previous.is_none() && edit.new.is_none());
        if ledger_only && !rewrite {
            return self.check_absence(
                paths,
                &patch.path,
                &patch.required_absences().cloned().collect(),
            );
        }
        if !ledger_only {
            paths.create_harness_parent(&patch.path)?;
        }
        CasFileWriter::default().update(&patch.path, |raw| {
            if self.target_path(paths)? != patch.path {
                return Err(Error::PathChanged);
            }
            if ledger_only && raw.is_none() {
                return Err(Error::ConcurrentWrite);
            }
            self.render_patch(raw, patch)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, time::Duration};
    #[test]
    fn probes_again_only_when_binary_changes() {
        struct Fake(Cell<usize>);
        impl VersionProbe for Fake {
            fn probe(&self, _: &Path) -> Result<Version, Error> {
                self.0.set(self.0.get() + 1);
                Ok((2, 1, 0))
            }
        }
        let bin = tempfile::NamedTempFile::new().unwrap();
        let fake = Fake(Cell::new(0));
        let mut cache = VersionCache::default();
        let first = cache.detect(bin.path(), &fake).unwrap();
        cache.detect(bin.path(), &fake).unwrap();
        assert_eq!(fake.0.get(), 1);
        bin.as_file()
            .set_modified(first.mtime + Duration::from_secs(10))
            .unwrap();
        cache.detect(bin.path(), &fake).unwrap();
        assert_eq!(fake.0.get(), 2);
    }
}
