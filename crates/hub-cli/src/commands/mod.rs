pub mod init;
pub mod rollback;
pub mod status;
pub mod sync;

use hub_adapters::{
    AntigravityAdapter, ClaudeAdapter, CodexAdapter, CommandProbe, HarnessAdapter, HarnessId,
    ReloadRequirement, VersionCache,
};
use hub_core::{
    config::{Config, Kind},
    planner::{Plan, Resolution},
    state::{Entries, FilePatch, Ownership, Store},
    Error, HostPaths,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::PathBuf,
};

const ADAPTERS: &[&dyn HarnessAdapter] = &[&ClaudeAdapter, &CodexAdapter, &AntigravityAdapter];

fn adapter_for(id: HarnessId) -> Result<&'static dyn HarnessAdapter, Error> {
    ADAPTERS
        .iter()
        .copied()
        .find(|a| a.id() == id)
        .ok_or(Error::InvalidState)
}

fn pending_adapter(store: &Store<'_>, tx: &str) -> Result<&'static dyn HarnessAdapter, Error> {
    let pending = store
        .ledger
        .pending
        .as_ref()
        .filter(|pending| pending.tx_id == tx)
        .ok_or(Error::UnknownTransaction)?;
    let journal = store.journal(tx)?;
    match journal.files.as_slice() {
        [file] if file.path == pending.path => adapter_for(file.harness),
        _ => Err(Error::InvalidState),
    }
}

// A pending intent belongs to its journal's adapter, even if the user
// changed enabled_harnesses before restarting the interrupted command.
fn open_store(paths: &HostPaths, write: bool) -> Result<Store<'_>, Error> {
    let mut store = Store::open(paths)?;
    if let Some(pending) = &store.ledger.pending {
        let adapter = pending_adapter(&store, &pending.tx_id)?;
        let session = Session::open(paths, &store, adapter)?;
        store.recover(
            &session.path,
            &session.entries,
            session.adapter.capabilities().app_mutable_subfields,
            write,
        )?;
    }
    Ok(store)
}

struct Session<'a> {
    paths: &'a HostPaths,
    adapter: &'static dyn HarnessAdapter,
    path: PathBuf,
    notices: Vec<String>,
    raw: Option<Vec<u8>>,
    entries: Entries,
    profiles: hub_adapters::ProfileKeys,
    ownership: Ownership,
}

impl<'a> Session<'a> {
    fn plans(
        paths: &'a HostPaths,
        store: &Store<'_>,
        choices: &BTreeMap<String, Resolution>,
    ) -> Result<Vec<(Self, Plan)>, Error> {
        let hub = Config::parse(
            Kind::Hub,
            &fs::read_to_string(paths.config_dir().join("hub.toml"))?,
        )?;
        // Preserve the existing Claude-only default. A new adapter must
        // never expand the write scope of an existing installation.
        let enabled = match hub.document().get("enabled_harnesses") {
            None => vec!["claude"],
            Some(list) => list
                .as_array()
                .ok_or(Error::InvalidServer)?
                .iter()
                .map(|id| id.as_str().ok_or(Error::InvalidServer))
                .collect::<Result<Vec<_>, _>>()?,
        };
        let mut plans = vec![];
        let mut used = BTreeSet::new();
        let mut routes = BTreeMap::<String, Vec<String>>::new();
        let mut targets = BTreeSet::new();
        let config = Config::parse(
            Kind::Mcp,
            &fs::read_to_string(paths.config_dir().join("mcp.toml"))?,
        )?;
        let adapters = ADAPTERS
            .iter()
            .filter(|a| enabled.contains(&a.id().name()))
            .collect::<Vec<_>>();
        let multiple = adapters.len() > 1;
        for &adapter in adapters {
            let mut session = Self::open(paths, store, adapter)?;
            if !targets.insert(session.path.clone()) {
                return Err(Error::InvalidDestination);
            }
            let desired = adapter.desired_with_notices(&config, &mut session.notices)?;
            // Resolve persisted aliases and exclusions before assigning an
            // unqualified CLI choice. An already resolved target cannot
            // claim a later collision in another harness.
            let mut selected = BTreeMap::new();
            if multiple && !choices.is_empty() {
                let unresolved = adapter
                    .target(session.path.clone(), &session.entries, &session.ownership)
                    .sync(desired.clone(), &BTreeMap::new())?;
                let names = hub_core::planner::DisplayNames::new(
                    &session.entries,
                    &unresolved.patch,
                    &unresolved.collisions,
                );
                for collision in &unresolved.collisions {
                    let id = collision.source_key();
                    // Multiple live spellings in one target share one source.
                    if selected.contains_key(&id) {
                        continue;
                    }
                    if let Some(choice) = choices.get(&id) {
                        routes.entry(id.clone()).or_default().push(format!(
                            "{}: {}",
                            adapter.id().name(),
                            names.collision(collision)
                        ));
                        used.insert(id.clone());
                        selected.insert(id, choice.clone());
                    }
                }
            } else {
                selected.clone_from(choices);
                used.extend(choices.keys().cloned());
            }
            let plan = adapter.plan(
                session.path.clone(),
                &session.entries,
                &session.ownership,
                desired,
                &selected,
            )?;
            for warning in adapter.warnings(paths, &session.profiles, &plan.patch.after)? {
                eprintln!("warning: {warning}");
            }
            plans.push((session, plan));
        }
        for matches in routes.values() {
            if matches.len() > 1 {
                for label in matches {
                    eprintln!("{label}");
                }
                return Err(Error::InvalidCollision);
            }
        }
        if used.len() != choices.len() {
            return Err(Error::InvalidCollision);
        }
        Ok(plans)
    }

    fn open(
        paths: &'a HostPaths,
        store: &Store<'_>,
        adapter: &'static dyn HarnessAdapter,
    ) -> Result<Self, Error> {
        let path = adapter.target_path(paths)?;
        // Resolve other harness names even when disabled, without reading
        // their configuration. An alias must never inherit another ledger.
        if ADAPTERS.iter().any(|other| {
            other.id() != adapter.id() && other.target_path(paths).is_ok_and(|p| p == path)
        }) {
            return Err(Error::InvalidDestination);
        }
        let raw = match fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let mut notices = Vec::new();
        let (entries, profiles) = if adapter.id() == HarnessId::Antigravity {
            (
                adapter.read_with_notices(raw.as_deref(), &mut notices)?,
                Default::default(),
            )
        } else {
            adapter.read_snapshot(raw.as_deref())?
        };
        let ownership = store.ledger.targets.get(&path).cloned().unwrap_or_default();
        if ownership.harness.is_some_and(|id| id != adapter.id()) {
            return Err(Error::InvalidDestination);
        }
        Ok(Self {
            paths,
            adapter,
            path,
            raw,
            profiles,
            notices,
            entries,
            ownership,
        })
    }

    // Refuse an unrenderable change before creating a backup or committing
    // any other target. CAS will render again against its own fresh snapshot.
    fn validate_patch(&self, patch: &FilePatch) -> Result<(), Error> {
        if !patch.edits.is_empty() {
            self.adapter.render_patch(self.raw.as_deref(), patch)?;
        }
        Ok(())
    }

    fn check_version(&self, patch: &FilePatch, cache: &mut VersionCache) -> Result<(), Error> {
        let entries = patch
            .edits
            .iter()
            .filter_map(|(k, e)| Some((k.clone(), e.new.clone()?)))
            .collect::<Entries>();
        if entries.is_empty() {
            return Ok(());
        }
        let name = self.adapter.binary();
        if let Some(version) = self.adapter.detect_version(cache, &CommandProbe)? {
            if let Err(error) = self.adapter.check_version(version, &entries) {
                let (major, minor, patch) = version.version;
                for &(field, minimum) in self.adapter.capabilities().min_versions {
                    if version.version < minimum && entries.values().any(|v| v.get(field).is_some())
                    {
                        let (a, b, c) = minimum;
                        eprintln!("warning: {name} version {major}.{minor}.{patch} is too old for {field} (requires {name} {a}.{b}.{c} or later).");
                    }
                }
                return Err(error);
            }
        } else {
            eprintln!("{name} not found on PATH. Cannot verify its version.");
        }
        Ok(())
    }

    fn commit(
        &self,
        store: &mut Store<'_>,
        tx: &str,
        rollback: bool,
        patch: &FilePatch,
        reload: ReloadRequirement,
    ) -> Result<(), Error> {
        let mutable = self.adapter.capabilities().app_mutable_subfields;
        store.begin(tx, rollback, patch, mutable)?;
        if let Err(error) = self.adapter.apply(self.paths, store.lock(), patch) {
            if !matches!(error, Error::InstallUncertain(_)) {
                store.finish(false, true)?;
            }
            return Err(error);
        }
        store.finish(true, true)?;
        if !patch.edits.is_empty() {
            match reload {
                ReloadRequirement::ReconnectMcp => println!(
                    "Claude Code — Restart Needed. Restart the session or reconnect via /mcp."
                ),
                ReloadRequirement::RestartSession => {
                    println!("Restart Needed. Restart Codex CLI / Desktop session.")
                }
                ReloadRequirement::RestartPanel => {
                    println!("Antigravity — Restart Needed. Click Restart in the /mcp panel.")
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
        let mut store = open_store(&paths, true).unwrap();
        let (session, plan) = Session::plans(&paths, &store, &BTreeMap::new())
            .unwrap()
            .pop()
            .unwrap();
        let journal = Journal::new(vec![plan.patch]).unwrap();
        store.record(&journal).unwrap();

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
            .commit(
                &mut store,
                &journal.tx_id,
                false,
                &journal.files[0],
                plan.reload,
            )
            .unwrap_err();
        assert!(
            matches!(error,Error::InstallUncertain(ref source) if matches!(**source,Error::VerificationFailed))
        );
        let target = session.path.clone();
        drop(store);
        assert!(
            matches!(open_store(&paths,true),Err(Error::RecoveryRequired(id)) if id==journal.tx_id)
        );
        let store = Store::open(&paths).unwrap();
        assert!(store.ledger.active.is_empty() && store.ledger.targets.is_empty());
        assert_eq!(store.ledger.pending.as_ref().unwrap().tx_id, journal.tx_id);
        assert!(store.journal(&journal.tx_id).is_ok());
        assert_eq!(fs::read(target).unwrap(), EXTERNAL);
    }
}
