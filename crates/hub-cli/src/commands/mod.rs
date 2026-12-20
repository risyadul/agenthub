pub mod init;
pub mod rollback;
pub mod status;
pub mod sync;

use hub_adapters::{ClaudeAdapter, CommandProbe, HarnessAdapter, ReloadRequirement, VersionCache};
use hub_core::{
    config::{Config, Kind},
    planner::{Plan, Resolution},
    state::{Entries, FilePatch, Ownership, Store},
    Error, HostPaths,
};
use std::{collections::BTreeMap, fs, io, path::PathBuf};

struct Session<'a> {
    paths: &'a HostPaths,
    store: Store<'a>,
    adapter: &'a dyn HarnessAdapter,
    path: PathBuf,
    entries: Entries,
    ownership: Ownership,
}

impl<'a> Session<'a> {
    fn enabled(paths: &'a HostPaths, write: bool) -> Result<Option<Self>, Error> {
        let store = Store::open(paths)?;
        let hub = Config::parse(
            Kind::Hub,
            &fs::read_to_string(paths.config_dir().join("hub.toml"))?,
        )?;
        if let Some(value) = hub.document().get("enabled_harnesses") {
            let ids = value.as_array().ok_or(Error::InvalidServer)?;
            if !ids.iter().all(|id| id.is_str()) {
                return Err(Error::InvalidServer);
            }
            if !ids
                .iter()
                .any(|id| id.as_str() == Some(ClaudeAdapter.id().name()))
            {
                return Ok(None);
            }
        }
        Self::open(paths, store, write).map(Some)
    }

    fn open(paths: &'a HostPaths, mut store: Store<'a>, write: bool) -> Result<Self, Error> {
        let adapter = &ClaudeAdapter;
        let path = adapter.target_path(paths)?;
        let raw = match fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let entries = adapter.read_entries(raw.as_deref())?;
        store.recover(
            &path,
            &entries,
            adapter.capabilities().app_mutable_subfields,
            write,
        )?;
        let ownership = store.ledger.targets.get(&path).cloned().unwrap_or_default();
        Ok(Self {
            paths,
            store,
            adapter,
            path,
            entries,
            ownership,
        })
    }
    fn plan(&self, choices: &BTreeMap<String, Resolution>) -> Result<Plan, Error> {
        let raw = fs::read_to_string(self.paths.config_dir().join("mcp.toml"))?;
        let config = Config::parse(Kind::Mcp, &raw)?;
        let desired = self.adapter.desired(&config)?;
        self.adapter.plan(
            self.path.clone(),
            &self.entries,
            &self.ownership,
            desired,
            choices,
        )
    }
    fn check_version(&self, patch: &FilePatch) -> Result<(), Error> {
        let entries = patch
            .edits
            .iter()
            .filter_map(|(k, e)| Some((k.clone(), e.new.clone()?)))
            .collect::<Entries>();
        if entries.is_empty() {
            return Ok(());
        }
        if let Some(version) = self
            .adapter
            .detect_version(&mut VersionCache::default(), &CommandProbe)?
        {
            self.adapter.check_version(version, &entries)?;
        } else {
            eprintln!("Claude Code not found on PATH. Cannot verify its version.");
        }
        Ok(())
    }
    fn commit(
        &mut self,
        tx: &str,
        rollback: bool,
        patch: &FilePatch,
        reload: ReloadRequirement,
    ) -> Result<(), Error> {
        let mutable = self.adapter.capabilities().app_mutable_subfields;
        self.store.begin(tx, rollback, patch, mutable)?;
        if let Err(error) = self.adapter.apply(self.paths, self.store.lock(), patch) {
            if !matches!(error, Error::InstallUncertain(_)) {
                self.store.finish(false, true)?;
            }
            return Err(error);
        }
        self.store.finish(true, true)?;
        if !patch.edits.is_empty() {
            match reload {
                ReloadRequirement::ReconnectMcp => println!(
                    "Claude Code — Restart Needed. Restart the session or reconnect via /mcp."
                ),
                ReloadRequirement::RestartSession => {
                    println!("Restart Needed. Restart the session.")
                }
                ReloadRequirement::RestartPanel => {
                    println!("Restart Needed. Click Restart in /mcp.")
                }
            }
        }
        Ok(())
    }
}
