use super::Session;
use hub_core::{
    config::validate_id,
    fs::cas_writer::sweep_stale,
    planner::{DisplayNames, ReloadRequirement, Resolution},
    state::{
        applied_snapshot::PLACEHOLDER, has_plain_maps, BackupSecretUri, FilePatch, Journal,
        PreparedJournal, Store,
    },
    Error, HostPaths,
};
use hub_secrets::{FileSecretStore, SecretStore, SecretValue};
use std::collections::BTreeMap;

enum Action {
    Clean,
    Rewrite(FilePatch),
    Commit(Box<McpCommit>),
}

struct McpCommit {
    journal: PreparedJournal,
    reload: ReloadRequirement,
    // Only the harness CAS may see a takeover's original preimage.
    takeover: Option<(FilePatch, BTreeMap<String, SecretValue>)>,
}

pub fn run(paths: &HostPaths, dry: bool, options: Vec<String>) -> Result<u8, Error> {
    let mut choices = BTreeMap::<String, Resolution>::new();
    for option in options {
        let (name, value) = option.split_once('=').ok_or(Error::InvalidCollision)?;
        validate_id(name)?;
        if choices
            .insert(name.to_ascii_lowercase(), value.parse()?)
            .is_some()
        {
            return Err(Error::InvalidCollision);
        }
    }
    hub_adapters::skills::guard_mounts(paths)?;
    // Recovery affects planning, but cannot change the ledger or discard
    // an attempt until the journal budget is known for every destination.
    let mut store = Store::open(paths)?;
    store.check_retention_sizes()?;
    super::recover_store(paths, &mut store, false)?;
    let plans = Session::plans(paths, &mut store, &choices)?;
    let enabled = plans.iter().map(|(s, _)| s.adapter.id()).collect();
    let skills = hub_adapters::skills::plan(paths, &store.ledger.skills, &enabled)?;
    execute(paths, store, plans, skills, dry, &mut Default::default())
}

pub(super) fn execute(
    paths: &HostPaths,
    mut store: Store<'_>,
    plans: Vec<(Session<'_>, hub_core::planner::Plan)>,
    mut skills: hub_core::planner::skills::Plan,
    dry: bool,
    report: &mut hub_server::dto::Review,
) -> Result<u8, Error> {
    for notice in &skills.notices {
        eprintln!("{notice}")
    }
    for line in &skills.diff {
        println!("{line}")
    }
    for (session, _) in &plans {
        for notice in &session.notices {
            eprintln!("{notice}");
        }
    }
    if plans.iter().any(|(_, plan)| !plan.collisions.is_empty()) {
        for (session, plan) in &plans {
            let names = DisplayNames::new(&session.entries, &plan.patch, &plan.collisions);
            for collision in &plan.collisions {
                let labels = names.collision(collision);
                let source = if validate_id(labels.source).is_ok() {
                    labels.source
                } else {
                    "SERVER"
                };
                let hint = if session
                    .adapter
                    .is_app_managed_mcp(labels.live, &serde_json::Value::Null)
                {
                    "AppManaged.".to_owned()
                } else {
                    format!(
                        "To replace the entry named {source}, use --collision {source}=takeover."
                    )
                };
                eprintln!("{}: {labels}. Use --collision {source}=rename:ALIAS or --collision {source}=exclude. {hint}",session.adapter.id().name());
            }
        }
        return Ok(2);
    }
    let mut versions = hub_adapters::VersionCache::default();
    super::check_skill_versions(&store.ledger.skills, &skills.after, &mut versions)?;
    // Preflight every destination before recording the first transaction.
    let mut actions = Vec::with_capacity(plans.len());
    let mut codex = None;
    for (mut session, plan) in plans {
        print!("{}", session.adapter.diff(&session.entries, &plan.patch)?);
        session.check_version(&plan.patch, &mut versions)?;
        let changed = plan.changed();
        let mut journal = Journal::new(vec![plan.patch])?;
        journal.runtime_before = std::mem::take(&mut session.runtime_before);
        let mut live = journal.files[0].clone();
        let backups = match prepare_takeover(&mut journal, &mut live, &session.selected) {
            Err(Error::UnsafeJournal) if dry => {
                eprintln!("{}", Error::UnsafeJournal);
                return Ok(2);
            }
            result => result?,
        };
        if !backups.is_empty() {
            FileSecretStore::under_lock(paths, store.lock()).list()?;
        }
        if session.rewrite || !live.edits.is_empty() {
            session
                .adapter
                .prepare_patch(session.raw.as_deref(), &mut live)?;
            journal.files[0].codex_layout.clone_from(&live.codex_layout);
        }
        if session.adapter.id() == hub_adapters::HarnessId::Codex
            && !live.edits.is_empty()
            && (skills.after.codex_config.is_some() || store.ledger.skills.codex_config.is_some())
        {
            codex = Some(
                session
                    .adapter
                    .render_patch(session.raw.as_deref(), &live)?,
            );
        }
        let action = if changed {
            Action::Commit(Box::new(McpCommit {
                journal: journal.prepare()?,
                reload: plan.reload,
                takeover: (!backups.is_empty()).then_some((live, backups)),
            }))
        } else if session.rewrite {
            Action::Rewrite(live)
        } else {
            Action::Clean
        };
        actions.push((session, action));
    }
    let skill_changes = skills.after != store.ledger.skills;
    let changed = skill_changes
        || actions
            .iter()
            .any(|(_, action)| !matches!(action, Action::Clean));
    // Preview skill edits against the projected Codex MCP document. Check
    // the cap before probing, then freeze the exact tier-specific journal
    // before any sweep, ledger migration or harness commit.
    let prepared_skill = if skill_changes {
        let mut journal = Journal::new(Vec::new())?;
        journal.skills = Some(hub_adapters::skills::change(
            store.ledger.skills.clone(),
            skills.after.clone(),
            codex.as_deref(),
        )?);
        journal.check_size()?;
        hub_adapters::skills::verify_installations(paths, &store.ledger.skills, &skills.after)?;
        if !dry {
            skills.prepare(paths, &store.ledger.skills)?;
            journal
                .skills
                .as_mut()
                .ok_or(Error::InvalidState)?
                .after
                .links = skills.after.links;
            Some(journal.prepare()?)
        } else {
            None
        }
    } else {
        None
    };
    if dry {
        return Ok(if changed { 2 } else { 0 });
    }
    // The store holds the process lock. Revalidate all paths before
    // sweeping any of them. First sync may have missing directories.
    let backups = paths.destination(std::path::Path::new("backups"))?;
    if backups != paths.data_dir().join("backups") {
        return Err(Error::PathChanged);
    }
    let mut directories = std::collections::BTreeSet::from([paths.data_dir(), backups.as_path()]);
    for (session, _) in &actions {
        if session.adapter.target_path(paths)? != session.path {
            return Err(Error::PathChanged);
        }
        directories.insert(session.path.parent().ok_or(Error::InvalidDestination)?);
    }
    for directory in directories {
        if directory.try_exists()? {
            sweep_stale(directory)?;
        }
    }

    store.flush_changes()?;
    store.resume_prune()?;
    super::recover_preparation(paths, &mut store)?;
    let mut publish = None;
    for (session, action) in actions {
        match action {
            Action::Clean => publish = session.snapshot,
            Action::Rewrite(patch) => {
                // Format-only changes do not consume a rollback slot.
                session
                    .adapter
                    .apply_with_rewrite(paths, store.lock(), &patch, true)?;
                println!(
                    "Rewrote {} configuration as strict JSON.",
                    session.adapter.id().name()
                );
                publish = session.snapshot;
            }
            Action::Commit(commit) => {
                publish = None;
                let McpCommit {
                    journal,
                    reload,
                    takeover,
                } = *commit;
                if let Some((_, backups)) = &takeover {
                    store.prepare_backups(journal.tx_id())?;
                    FileSecretStore::under_lock(paths, store.lock()).set_many(backups)?;
                }
                let journal = store.record_prepared(journal)?;
                let live = takeover
                    .as_ref()
                    .map_or(&journal.files[0], |(patch, _)| patch);
                session.commit(&mut store, &journal.tx_id, false, live, reload)?;
                report.transactions.push(journal.tx_id.clone());
                println!("Applied transaction {}", journal.tx_id);
            }
        }
    }
    if let Some(prepared) = prepared_skill {
        let journal = store.record_prepared(prepared)?;
        hub_adapters::skills::commit(paths, &mut store, &journal, false)?;
        report.transactions.push(journal.tx_id.clone());
        println!("Applied skill transaction {}", journal.tx_id);
    }
    if let Some(snapshot) = publish {
        snapshot.save(paths, store.lock())?;
    }
    if !changed {
        println!("Already in sync.");
    }
    super::prune(paths, &mut store)?;
    Ok(0)
}

/// Keep the original preimage for the harness CAS only. Validate the entire
/// sanitized inverse before storing even one backup credential.
pub(super) fn prepare_takeover(
    journal: &mut Journal,
    live: &mut FilePatch,
    choices: &BTreeMap<String, Resolution>,
) -> Result<BTreeMap<String, SecretValue>, Error> {
    let mut backups = BTreeMap::new();
    let patch = &mut journal.files[0];
    for (server, edit) in &mut patch.edits {
        let Some(previous) = edit.previous.as_mut().filter(|v| has_plain_maps(v)) else {
            continue;
        };
        if patch.before.keys.contains_key(server)
            || !matches!(
                choices.get(&server.to_ascii_lowercase()),
                Some(Resolution::Takeover)
            )
        {
            continue;
        }
        for field in ["env", "headers", "http_headers"] {
            let Some(map) = previous.get_mut(field).and_then(|v| v.as_object_mut()) else {
                continue;
            };
            for (key, value) in map {
                let uri = BackupSecretUri::new(&journal.tx_id, patch.harness, server, key)?;
                let text = value.as_str().ok_or(Error::UnsafeJournal)?;
                if text == PLACEHOLDER {
                    continue;
                }
                if backups
                    .insert(uri.as_str().to_owned(), SecretValue::new(text)?)
                    .is_some()
                {
                    return Err(Error::UnsafeJournal);
                }
                *value = PLACEHOLDER.into();
                edit.secret_refs.push(uri);
            }
        }
        live.edits
            .get_mut(server)
            .unwrap()
            .secret_refs
            .clone_from(&edit.secret_refs);
    }
    journal.validate()?;
    Ok(backups)
}
