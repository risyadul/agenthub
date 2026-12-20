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

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{fs::cas_writer::AFTER_HARNESS_INSTALL, state::Journal, HostEnv};

    #[test]
    fn r2_verification_failure_preserves_pending_across_session_reopen() {
        let home = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
        }
        let paths = HostPaths::resolve(&HostEnv::isolated(home.path())).unwrap();
        init::run(&paths).unwrap();
        fs::write(
            paths.config_dir().join("mcp.toml"),
            "schema_version=1\n[servers.demo]\ncommand='planned'",
        )
        .unwrap();
        let mut session = Session::enabled(&paths, true).unwrap().unwrap();
        let plan = session.plan(&BTreeMap::new()).unwrap();
        let journal = Journal::new(vec![plan.patch]).unwrap();
        session.store.record(&journal).unwrap();

        // Replace the actual installed bytes before the public writer's
        // verification read. The session must see the mapped error.
        const EXTERNAL: &[u8] = br#"{"mcpServers":{"demo":{"command":"external"}}}"#;
        AFTER_HARNESS_INSTALL.set(Some(|path| {
            let installed: serde_json::Value =
                serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(installed["mcpServers"]["demo"]["command"], "planned");
            fs::write(path, EXTERNAL).unwrap();
        }));
        let error = session
            .commit(&journal.tx_id, false, &journal.files[0], plan.reload)
            .unwrap_err();
        assert!(
            matches!(error,Error::InstallUncertain(ref source) if matches!(**source,Error::VerificationFailed))
        );
        let target = session.path.clone();
        drop(session);
        assert!(
            matches!(Session::enabled(&paths,true),Err(Error::RecoveryRequired(id)) if id==journal.tx_id)
        );
        let store = Store::open(&paths).unwrap();
        assert!(store.ledger.active.is_empty() && store.ledger.targets.is_empty());
        assert_eq!(store.ledger.pending.as_ref().unwrap().tx_id, journal.tx_id);
        assert!(store.journal(&journal.tx_id).is_ok());
        assert_eq!(fs::read(target).unwrap(), EXTERNAL);
    }
}
