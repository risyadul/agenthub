pub mod adopt;
pub mod doctor;
pub mod eject;
pub mod init;
mod mcp_headers;
mod review;
mod revision;
pub mod rollback;
mod run_mcp;
pub mod runtime;
pub mod secret;
pub mod status;
pub mod sync;
pub mod ui;

use hub_adapters::{
    CommandProbe, HarnessAdapter, HarnessId, ReloadRequirement, VersionCache, ADAPTERS,
};
use hub_core::{
    config::{Config, Kind},
    planner::{Plan, Resolution},
    state::{
        AppliedSnapshot, Choice, Edit, Entries, FilePatch, Ownership, Retention, RuntimeSpec, Store,
    },
    Error, HostPaths,
};
use hub_secrets::{FileSecretStore, SecretStore};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::PathBuf,
};

fn prune(paths: &HostPaths, store: &mut Store<'_>) -> Result<usize, Error> {
    store.prune(Retention::default(), |lock, tx| {
        FileSecretStore::under_lock(paths, lock).delete_backup_prefix(tx)
    })
}

fn retire_aborted(paths: &HostPaths, store: &mut Store<'_>, tx: &str) -> Result<(), Error> {
    store.retire_aborted(tx, |lock, tx| {
        FileSecretStore::under_lock(paths, lock).delete_backup_prefix(tx)
    })
}

fn recover_preparation(paths: &HostPaths, store: &mut Store<'_>) -> Result<(), Error> {
    store.recover_preparation(|lock, tx| {
        FileSecretStore::under_lock(paths, lock).delete_backup_prefix(tx)
    })
}

fn adapter_for(id: HarnessId) -> Result<&'static dyn HarnessAdapter, Error> {
    ADAPTERS
        .iter()
        .copied()
        .find(|a| a.id() == id)
        .ok_or(Error::InvalidState)
}

// A pending intent belongs to its journal's adapter, even if the user
// changed enabled_harnesses before restarting the interrupted command.
fn open_store(paths: &HostPaths, write: bool) -> Result<Store<'_>, Error> {
    hub_adapters::skills::guard_mounts(paths)?;
    let mut store = Store::open(paths)?;
    recover_store(paths, &mut store, write)?;
    Ok(store)
}

fn recover_store(paths: &HostPaths, store: &mut Store<'_>, write: bool) -> Result<(), Error> {
    if let Some(pending) = &store.ledger.pending_skills {
        return Err(Error::RecoveryRequired(pending.tx_id.clone()));
    }
    if write {
        store.resume_prune()?;
        recover_preparation(paths, store)?;
    }
    if let Some(id) = store.pending_harness()? {
        let attempt = store
            .ledger
            .pending
            .as_ref()
            .filter(|p| write && !p.rollback && p.has_backups)
            .map(|p| p.tx_id.clone());
        let adapter = adapter_for(id)?;
        let path = adapter.target_path(paths)?;
        let entries = adapter.read_entries(read_target(&path)?.as_deref())?;
        store.recover(
            &path,
            &entries,
            adapter.capabilities().app_mutable_subfields,
            write,
        )?;
        if let Some(tx) = attempt {
            retire_aborted(paths, store, &tx)?;
        }
    }
    Ok(())
}

fn read_target(path: &std::path::Path) -> Result<Option<Vec<u8>>, Error> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn check_skill_versions(
    old: &hub_core::skills::State,
    next: &hub_core::skills::State,
    cache: &mut VersionCache,
) -> Result<(), Error> {
    if next.tracked_antigravity_excludes == old.tracked_antigravity_excludes {
        return Ok(());
    }
    let adapter = adapter_for(HarnessId::Antigravity)?;
    if let Some(version) = adapter.detect_version(cache, &CommandProbe)? {
        for &(field, (a, b, c)) in adapter.capabilities().min_versions {
            if matches!(field, "skills.json" | ".agents/skills") && version.version < (a, b, c) {
                eprintln!("warning: {field} requires agy {a}.{b}.{c} or later.");
                return Err(Error::UnsupportedVersion);
            }
        }
    }
    Ok(())
}

struct Session<'a> {
    paths: &'a HostPaths,
    adapter: &'static dyn HarnessAdapter,
    path: PathBuf,
    notices: Vec<String>,
    rewrite: bool,
    raw: Option<Vec<u8>>,
    entries: Entries,
    profiles: hub_adapters::ProfileKeys,
    ownership: Ownership,
    selected: BTreeMap<String, Resolution>,
    native_install: Option<eject::Install>,
    snapshot: Option<AppliedSnapshot>,
    runtime_before: BTreeMap<String, RuntimeSpec>,
}

impl<'a> Session<'a> {
    fn plans(
        paths: &'a HostPaths,
        store: &mut Store<'_>,
        choices: &BTreeMap<String, Resolution>,
    ) -> Result<Vec<(Self, Plan)>, Error> {
        Self::scoped_plans(paths, Some(store), choices, &BTreeMap::new())
    }

    fn scoped_plans(
        paths: &'a HostPaths,
        mut store: Option<&mut Store<'_>>,
        choices: &BTreeMap<String, Resolution>,
        scoped: &review::Choices,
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
        if enabled
            .iter()
            .any(|name| !ADAPTERS.iter().any(|a| a.id().name() == *name))
        {
            return Err(Error::InvalidServer);
        }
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
        let stored = store
            .as_ref()
            .map(|s| s.applied_snapshot())
            .transpose()?
            .flatten();
        let migrating = stored.is_none();
        if migrating && store.as_ref().is_some_and(|s| s.ledger.snapshot_required) {
            return Err(Error::InvalidState);
        }
        let mut snapshot = stored.unwrap_or_else(|| AppliedSnapshot::empty(paths));
        for &adapter in adapters {
            let mut session = Self::read(paths, store.as_deref_mut(), adapter)?;
            if !targets.insert(session.path.clone()) {
                return Err(Error::InvalidDestination);
            }
            let mut desired = adapter.desired_with_notices(&config, &mut session.notices)?;
            let plugins =
                hub_core::plugins::Plugins::discover(paths, adapter.id(), session.raw.as_deref())?;
            let notice = |source: &str| {
                format!(
                    "{} {} COVERED_BY_PLUGIN",
                    adapter.id().name(),
                    hub_core::redact::text(source)
                )
            };
            desired.retain(|source, logical| {
                if plugins.contains(logical) {
                    session.notices.push(notice(source));
                    return false;
                }
                true
            });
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
            if let Some(local) = scoped.get(&adapter.id()) {
                let baseline = adapter
                    .target(session.path.clone(), &session.entries, &session.ownership)
                    .sync(desired.clone(), &BTreeMap::new())?;
                for (selector, decision) in local {
                    let id = baseline
                        .collisions
                        .iter()
                        .map(|c| c.source_key())
                        .find(|name| name == selector || revision::handle(name) == *selector)
                        .ok_or(Error::InvalidCollision)?;
                    if selected.insert(id, decision.clone()).is_some() {
                        return Err(Error::InvalidCollision);
                    }
                }
            }
            let mut native = Entries::new();
            let exe = std::env::current_exe()?;
            for (source, logical) in &desired {
                let lower = source.to_ascii_lowercase();
                let name = match selected.get(&lower) {
                    Some(Resolution::Rename(alias)) => alias,
                    None => match session.ownership.choices.get(&lower) {
                        Some(Choice::Rename(alias)) => alias,
                        _ => source,
                    },
                    _ => source,
                };
                let key = session
                    .entries
                    .keys()
                    .chain(session.ownership.keys.keys())
                    .find(|key| key.eq_ignore_ascii_case(name))
                    .unwrap_or(name);
                let mut emitted = logical.clone();
                hub_adapters::bind_helpers(adapter, paths, &exe, key, &mut emitted)?;
                if plugins.covers(logical, &emitted) {
                    session.notices.push(notice(source));
                } else {
                    native.insert(source.clone(), emitted);
                }
            }
            desired.retain(|name, _| native.contains_key(name));
            let mut plan = adapter.plan(
                session.path.clone(),
                &session.entries,
                &session.ownership,
                native,
                &selected,
            )?;
            session.selected = selected;
            if plan.collisions.is_empty() {
                if migrating {
                    let legacy = AppliedSnapshot::from_owned(paths, &session.entries, &plan.patch)?;
                    snapshot.replace_runtime(adapter.id(), legacy.runtime(adapter.id()));
                }
                session.plan_runtime(desired, &mut plan, &mut snapshot)?;
            }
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
        if used.len() != choices.len()
            || scoped
                .keys()
                .any(|id| !plans.iter().any(|(s, _)| s.adapter.id() == *id))
        {
            return Err(Error::InvalidCollision);
        }
        Ok(plans)
    }

    fn open(
        paths: &'a HostPaths,
        store: &mut Store<'_>,
        adapter: &'static dyn HarnessAdapter,
    ) -> Result<Self, Error> {
        Self::read(paths, Some(store), adapter)
    }
    fn read(
        paths: &'a HostPaths,
        store: Option<&mut Store<'_>>,
        adapter: &'static dyn HarnessAdapter,
    ) -> Result<Self, Error> {
        let path = adapter.target_path(paths)?;
        let raw = read_target(&path)?;
        let read = adapter.read_target(raw.as_deref())?;
        let ownership = store
            .map(|store| {
                store.verified_ownership(
                    &path,
                    adapter.id(),
                    &read.entries,
                    adapter.capabilities().app_mutable_subfields,
                )
            })
            .transpose()?
            .unwrap_or_default();
        Ok(Self {
            paths,
            adapter,
            path,
            raw,
            profiles: read.profiles,
            notices: read.rewrite_notice.into_iter().map(String::from).collect(),
            entries: read.entries,
            rewrite: read.rewrite_notice.is_some(),
            ownership,
            selected: BTreeMap::new(),
            native_install: None,
            snapshot: None,
            runtime_before: BTreeMap::new(),
        })
    }

    fn plan_runtime(
        &mut self,
        desired: Entries,
        plan: &mut Plan,
        snapshot: &mut AppliedSnapshot,
    ) -> Result<(), Error> {
        let before = snapshot.runtime(self.adapter.id());
        let mut after = BTreeMap::new();
        for (source, entry) in desired {
            let name = match plan.patch.after.choices.get(&source.to_ascii_lowercase()) {
                Some(Choice::Exclude) => continue,
                Some(Choice::Rename(alias)) => alias,
                None => &source,
            };
            let Some(key) = plan
                .patch
                .after
                .keys
                .keys()
                .find(|k| k.eq_ignore_ascii_case(name))
            else {
                continue;
            };
            // Keep unsafe desired entries available for a redacted dry-run.
            if !hub_core::state::safe_entry(
                plan.patch
                    .edits
                    .get(key)
                    .and_then(|e| e.new.as_ref())
                    .or_else(|| self.entries.get(key))
                    .ok_or(Error::InvalidServer)?,
            ) {
                continue;
            }
            let spec = RuntimeSpec::from_entry(&entry)?;
            // Changing just a URI leaves the native command identical,
            // but still needs a transaction and its own rollback boundary.
            if before.get(key) != Some(&spec) && !plan.patch.edits.contains_key(key) {
                let live = self.entries.get(key).cloned();
                plan.patch.edits.insert(
                    key.clone(),
                    Edit {
                        previous: live.clone(),
                        new: live,
                        secret_refs: vec![],
                    },
                );
            }
            after.insert(key.clone(), spec);
        }
        self.runtime_before = before
            .into_iter()
            .filter(|(key, _)| {
                plan.patch.edits.contains_key(key) || !plan.patch.after.keys.contains_key(key)
            })
            .collect();
        snapshot.replace_runtime(self.adapter.id(), after);
        self.snapshot = Some(snapshot.clone());
        Ok(())
    }

    // Refuse an unrenderable change before creating a backup or committing
    // any other target. CAS will render again against its own fresh snapshot.
    fn validate_patch(&self, patch: &FilePatch) -> Result<(), Error> {
        if self.rewrite || !patch.edits.is_empty() {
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
        store.begin_with_snapshot(tx, rollback, patch, mutable, self.snapshot.clone())?;
        let installed = match &self.native_install {
            Some(install) => install.apply(self, patch),
            None => self
                .adapter
                .apply_with_rewrite(self.paths, store.lock(), patch, self.rewrite),
        };
        if let Err(error) = installed {
            if !matches!(error, Error::InstallUncertain(_)) {
                store.finish(false, true)?;
                retire_aborted(self.paths, store, tx)?;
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
        let (session, plan) = Session::plans(&paths, &mut store, &BTreeMap::new())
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

#[cfg(test)]
mod skill_recovery {
    use super::*;
    fn partial(count: usize, applied: bool) {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        }
        let paths = HostPaths::resolve(&hub_core::HostEnv::isolated(temp.path())).unwrap();
        init::run(&paths).unwrap();
        let src = paths.config_dir().join("skills/demo");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("SKILL.md"), "body").unwrap();
        fs::write(paths.config_dir().join("hub.toml"),"schema_version=1\nenabled_harnesses=['claude','codex']\n[skills.demo]\nmanual_only=true\n").unwrap();
        hub_core::skills::INTERRUPT_AFTER.set(Some(count));
        assert!(sync::run(&paths, false, vec![]).is_err());
        let tx = Store::open(&paths)
            .unwrap()
            .ledger
            .pending_skills
            .unwrap()
            .tx_id;
        let first = temp.path().join(".claude/skills/demo");
        let second = temp.path().join(".agents/skills/demo");
        assert_eq!(first.exists(), count == 3);
        assert!(!second.exists());
        assert!(fs::read_to_string(src.join("SKILL.md"))
            .unwrap()
            .contains("disable-model-invocation"));
        let md = src.join("SKILL.md");
        let projected = fs::read(&md).unwrap();
        fs::write(&md, "a later edit").unwrap();
        assert!(rollback::run(&paths, Some(tx.clone()), false, Some(applied)).is_err());
        assert_eq!(fs::read(&md).unwrap(), b"a later edit");
        assert_eq!(
            Store::open(&paths)
                .unwrap()
                .ledger
                .pending_skills
                .unwrap()
                .tx_id,
            tx
        );
        fs::write(&md, projected).unwrap();
        rollback::run(&paths, Some(tx), false, Some(applied)).unwrap();
        assert_eq!(first.exists(), applied);
        assert_eq!(second.exists(), applied);
        assert_eq!(src.join("agents/openai.yaml").exists(), applied);
        if !applied {
            assert_eq!(fs::read(src.join("SKILL.md")).unwrap(), b"body");
            sync::run(&paths, false, vec![]).unwrap();
        }
        // The same boundary must be reversible when the interrupted
        // operation itself is an inverse.
        hub_core::skills::INTERRUPT_AFTER.set(Some(count));
        assert!(rollback::run(&paths, None, false, None).is_err());
        let pending = Store::open(&paths).unwrap().ledger.pending_skills.unwrap();
        assert!(pending.rollback);
        rollback::run(&paths, Some(pending.tx_id), false, Some(applied)).unwrap();
        if !applied {
            assert!(first.exists() && second.exists());
            rollback::run(&paths, None, false, None).unwrap();
        }
        assert_eq!(fs::read(src.join("SKILL.md")).unwrap(), b"body");
        assert!(!first.exists() && !second.exists() && !src.join("agents").exists());
        let state = Store::open(&paths).unwrap().ledger;
        assert!(state.skills.empty() && state.active.is_empty() && state.pending_skills.is_none());
    }
    #[test]
    fn r1_block_003_policy_apply() {
        partial(1, true)
    }
    #[test]
    fn r1_block_003_policy_abort() {
        partial(1, false)
    }
    #[test]
    fn r1_block_003_link_apply() {
        partial(3, true)
    }
    #[test]
    fn r1_block_003_link_abort() {
        partial(3, false)
    }
}

#[cfg(test)]
mod round2;
