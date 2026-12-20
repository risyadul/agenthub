use super::{sync::prepare_takeover, Session};
use hub_adapters::{bind_helpers, ADAPTERS};
use hub_core::{
    adopt::{self, skills::Skills, Document, Import},
    config::Kind,
    planner::Resolution,
    plugins::Plugins,
    state::{AppliedSnapshot, Entries, Journal, Ledger, Ownership, RuntimeSpec, Store},
    Error, HostPaths,
};
use hub_secrets::{FileSecretStore, SecretValue};
use std::collections::BTreeMap;

pub fn run(paths: &HostPaths, dry: bool) -> Result<u8, Error> {
    execute(paths, dry, None).map(|_| 0)
}

pub fn dashboard(
    paths: &HostPaths,
    input: Option<hub_server::dto::Adoption>,
) -> Result<adopt::Preview, Error> {
    execute(paths, input.is_none(), Some(input.unwrap_or_default()))
}

fn execute(
    paths: &HostPaths,
    dry: bool,
    dashboard: Option<hub_server::dto::Adoption>,
) -> Result<adopt::Preview, Error> {
    let interactive = dashboard.is_some();
    let options = dashboard.unwrap_or_default();
    // Guard both declared and newly discovered mounts before the first
    // possible write, including creation of the transaction lock.
    let mut hub = Document::load(paths.config_dir(), Kind::Hub)?;
    let mut mcp = Document::load(paths.config_dir(), Kind::Mcp)?;
    let selecting = interactive && !dry;
    let mut review = adopt::Review::default();
    review.document(&hub);
    review.document(&mcp);
    let enabled = adopt::enabled(&mut hub.config, &mcp.config)?;
    let mut skills = Skills::choose(
        paths,
        &mut hub.config,
        &enabled,
        &options.choices,
        selecting.then_some(&options.skills),
    )?;
    let mut requested = std::collections::BTreeSet::new();
    for (root, name) in &options.cleanup {
        if !requested.insert((root, name))
            || !skills
                .dangling
                .iter()
                .any(|(id, n)| id == root && n == name)
        {
            return Err(Error::SkillConflict);
        }
    }
    hub_adapters::skills::guard_config(paths, &hub.config)?;
    paths.check_secret_paths()?;
    let mut store = if dry {
        None
    } else {
        let mut store = if interactive {
            Store::try_open(paths)?
        } else {
            Store::open(paths)?
        };
        hub.verify()?;
        mcp.verify()?;
        store.check_retention_sizes()?;
        super::recover_store(paths, &mut store, false)?;
        Some(store)
    };
    // The route holds try_existing for a preview. Loading the ledger must
    // never create a lock or publish an ownership upgrade.
    let mut projected = if interactive && dry {
        Some(Ledger::preview(paths)?)
    } else {
        None
    };
    let mut snapshot = match store.as_ref() {
        None => AppliedSnapshot::empty(paths),
        Some(store) => match store.applied_snapshot()? {
            Some(snapshot) => snapshot,
            None if store.ledger.snapshot_required || !store.ledger.targets.is_empty() => {
                return Err(Error::InvalidState)
            }
            None => AppliedSnapshot::empty(paths),
        },
    };
    let mut import = Import::default();
    let mut sessions = vec![];
    let mut native_inputs = vec![];
    for &adapter in ADAPTERS {
        let id = adapter.id();
        if !enabled.contains(&id) {
            continue;
        }
        let path = adapter.target_path(paths)?;
        let raw = adopt::read(&path)?;
        if selecting {
            let mut stamp = adopt::Review::default();
            stamp.observe(raw.as_deref().unwrap_or_default());
            native_inputs.push((path.clone(), raw.is_some(), stamp));
        }
        review.observe(path.as_os_str().as_encoded_bytes());
        review.observe(&[raw.is_some() as u8]);
        review.observe(raw.as_deref().unwrap_or_default());
        let read = adapter.read_target(raw.as_deref())?;
        let ownership = if let Some(store) = &mut store {
            store.verified_ownership(&path, id, &read.entries, id.mutable_fields())?
        } else if let Some(ledger) = &mut projected {
            ledger.project_ownership(paths, &path, id, &read.entries, id.mutable_fields())?
        } else {
            Ownership::default()
        };
        let plugins = Plugins::discover(paths, id, raw.as_deref())?;
        let existing = adapter.desired(&mcp.config)?;
        let mut candidates = read.entries.clone();
        candidates.retain(|key, _| {
            !existing
                .keys()
                .chain(ownership.keys.keys())
                .any(|k| k.eq_ignore_ascii_case(key))
                && !ownership.choices.contains_key(&key.to_ascii_lowercase())
                && !mcp
                    .config
                    .document()
                    .get("servers")
                    .and_then(|s| s.as_table_like())
                    .is_some_and(|s| s.iter().any(|(k, _)| k.eq_ignore_ascii_case(key)))
        });
        import.scan(id, &candidates, &plugins, |name, entry| {
            adapter.is_app_managed_mcp(name, entry)
        });
        sessions.push((
            Session {
                paths,
                adapter,
                path,
                raw,
                entries: read.entries,
                profiles: read.profiles,
                ownership,
                notices: vec![],
                rewrite: false,
                selected: BTreeMap::new(),
                native_install: None,
                snapshot: None,
                runtime_before: BTreeMap::new(),
            },
            plugins,
            read.rewrite_notice,
        ));
    }
    review.observe(&serde_json::to_vec(&import.discoveries).map_err(|_| Error::InvalidServer)?);
    review.observe(&serde_json::to_vec(&skills.dangling).map_err(|_| Error::InvalidSkill)?);
    review.observe(&serde_json::to_vec(&skills.groups).map_err(|_| Error::InvalidSkill)?);
    review.observe_skills(&skills.review);
    if selecting {
        if review != options.review {
            return Err(Error::ConcurrentWrite);
        }
        import.select(&options.servers)?;
    }
    let preview = adopt::Preview {
        review,
        servers: std::mem::take(&mut import.discoveries),
        skills: std::mem::take(&mut skills.groups),
        dangling: skills.dangling.clone(),
        rotate: import.recommend_rotation,
    };
    if !interactive {
        for line in import.notices.iter().chain(&skills.notices) {
            println!("{line}")
        }
    }
    import.merge(&mut mcp.config)?;
    let mut actions = vec![];
    let mut versions = Default::default();
    for (mut session, plugins, rewrite) in sessions {
        let adapter = session.adapter;
        let id = adapter.id();
        let mut logical = adapter.desired(&mcp.config)?;
        let mut native = Entries::new();
        let mut runtime = snapshot.runtime(id);
        let mut choices = BTreeMap::new();
        for name in import.names_for(id) {
            let entry = logical.remove(name).ok_or(Error::InvalidServer)?;
            let mut emitted = entry.clone();
            bind_helpers(
                adapter,
                paths,
                &std::env::current_exe()?,
                name,
                &mut emitted,
            )?;
            if plugins.covers(&entry, &emitted) {
                eprintln!("COVERED_BY_PLUGIN. Refusing conflicting helper.");
                return Err(Error::InvalidCollision);
            }
            if runtime
                .insert(name.clone(), RuntimeSpec::from_entry(&entry)?)
                .is_some()
            {
                return Err(Error::InvalidState);
            }
            choices.insert(name.to_ascii_lowercase(), Resolution::Takeover);
            native.insert(name.to_owned(), emitted);
        }
        if native.is_empty() {
            continue;
        }
        if let Some(notice) = rewrite {
            eprintln!("{notice}")
        }
        // Only plan the new names. Existing ownership and staged edits
        // must survive without being reconciled as part of adoption.
        let mut plan = adapter.plan(
            session.path.clone(),
            &session.entries,
            &Ownership::default(),
            native,
            &choices,
        )?;
        if !plan.collisions.is_empty() {
            return Err(Error::InvalidCollision);
        }
        plan.patch.before = session.ownership.clone();
        plan.patch.after.keys.extend(session.ownership.keys.clone());
        plan.patch
            .after
            .choices
            .clone_from(&session.ownership.choices);
        snapshot.replace_runtime(id, runtime);
        session.snapshot = Some(snapshot.clone());
        if !dry {
            session.check_version(&plan.patch, &mut versions)?;
        }
        let mut journal = Journal::new(vec![plan.patch])?;
        let mut live = journal.files[0].clone();
        let backups = prepare_takeover(&mut journal, &mut live, &choices)?;
        adapter.prepare_patch(session.raw.as_deref(), &mut live)?;
        journal.files[0].codex_layout.clone_from(&live.codex_layout);
        actions.push((session, journal.prepare()?, live, backups, plan.reload));
    }
    if !interactive && import.recommend_rotation {
        eprintln!("Rotate credentials previously stored in plaintext. Check harness backups and recovery files for old copies.");
    }
    let active = import
        .into_credentials()
        .into_iter()
        .map(|(k, v)| Ok((k, SecretValue::new(v)?)))
        .collect::<Result<BTreeMap<_, _>, Error>>()?;
    let Some(mut store) = store else {
        return Ok(preview);
    };
    if selecting {
        // Version probes may have yielded to an external editor. Check the
        // concrete sources again under the lock before touching any link.
        hub.verify()?;
        mcp.verify()?;
        for (path, existed, stamp) in native_inputs {
            let raw = adopt::read(&path)?;
            let mut now = adopt::Review::default();
            now.observe(raw.as_deref().unwrap_or_default());
            if raw.is_some() != existed || stamp != now {
                return Err(Error::ConcurrentWrite);
            }
        }
        let mut current = Document::load(paths.config_dir(), Kind::Hub)?;
        let rescan =
            Skills::plan(paths, &mut current.config, &enabled).map_err(|_| Error::SkillConflict)?;
        if rescan.review != skills.review || rescan.dangling != skills.dangling {
            return Err(Error::SkillConflict);
        }
        if !options.servers.is_empty() || !options.skills.is_empty() {
            paths.check_config_dir()?;
        }
        // Cleanup may fail midway. No adopted credentials or definitions
        // have been published yet. Refresh lists only the remaining links.
        skills
            .cleanup(paths, &options.cleanup)
            .map_err(|_| Error::SkillConflict)?;
        if options.servers.is_empty() && options.skills.is_empty() {
            skills.apply(paths, &mut store)?;
            return Ok(preview);
        }
    }
    paths.check_config_dir()?;
    store.flush_changes()?;
    store.resume_prune()?;
    super::recover_preparation(paths, &mut store)?;
    if !active.is_empty() {
        FileSecretStore::under_lock(paths, store.lock()).import(&active)?;
    }
    paths.create_config_dir()?;
    hub.save()?;
    mcp.save()?;
    skills.apply(paths, &mut store)?;
    for (session, prepared, live, backups, reload) in actions {
        if !backups.is_empty() {
            store.prepare_backups(prepared.tx_id())?;
            FileSecretStore::under_lock(paths, store.lock()).set_many(&backups)?;
        }
        let journal = store.record_prepared(prepared)?;
        session.commit(&mut store, &journal.tx_id, false, &live, reload)?;
        if !interactive {
            println!("Adopted transaction {}", journal.tx_id);
        }
    }
    super::prune(paths, &mut store)?;
    Ok(preview)
}
