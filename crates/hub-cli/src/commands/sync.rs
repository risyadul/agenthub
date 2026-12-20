use super::Session;
use hub_core::{
    config::validate_id,
    fs::cas_writer::sweep_stale,
    planner::{DisplayNames, ReloadRequirement, Resolution},
    state::{FilePatch, Journal, PreparedJournal, Retention, Store},
    Error, HostPaths,
};
use std::collections::BTreeMap;

enum Action {
    Clean,
    Rewrite(FilePatch),
    Commit(Box<PreparedJournal>, ReloadRequirement),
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
    let mut skills = hub_adapters::skills::plan(paths, &store.ledger.skills, &enabled)?;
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
    for (session, mut plan) in plans {
        print!("{}", session.adapter.diff(&session.entries, &plan.patch)?);
        session.check_version(&plan.patch, &mut versions)?;
        if plan.unsafe_for_backup() {
            if dry {
                eprintln!("{}", Error::UnsafeJournal);
                return Ok(2);
            }
            return Err(Error::UnsafeJournal);
        }
        if session.rewrite || !plan.patch.edits.is_empty() {
            session
                .adapter
                .prepare_patch(session.raw.as_deref(), &mut plan.patch)?;
        }
        if session.adapter.id() == hub_adapters::HarnessId::Codex
            && !plan.patch.edits.is_empty()
            && (skills.after.codex_config.is_some() || store.ledger.skills.codex_config.is_some())
        {
            codex = Some(
                session
                    .adapter
                    .render_patch(session.raw.as_deref(), &plan.patch)?,
            );
        }
        let action = if plan.changed() {
            Action::Commit(
                Box::new(Journal::new(vec![plan.patch])?.prepare()?),
                plan.reload,
            )
        } else if session.rewrite {
            Action::Rewrite(plan.patch)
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
    for (session, action) in actions {
        match action {
            Action::Clean => (),
            Action::Rewrite(patch) => {
                // Format-only changes do not consume a rollback slot.
                session
                    .adapter
                    .apply_with_rewrite(paths, store.lock(), &patch, true)?;
                println!(
                    "Rewrote {} configuration as strict JSON.",
                    session.adapter.id().name()
                );
            }
            Action::Commit(prepared, reload) => {
                let journal = store.record_prepared(*prepared)?;
                session.commit(&mut store, &journal.tx_id, false, &journal.files[0], reload)?;
                println!("Applied transaction {}", journal.tx_id);
            }
        }
    }
    if let Some(prepared) = prepared_skill {
        let journal = store.record_prepared(prepared)?;
        hub_adapters::skills::commit(paths, &mut store, &journal, false)?;
        println!("Applied skill transaction {}", journal.tx_id);
    }
    if !changed {
        println!("Already in sync.");
    }
    store.prune(Retention::default(), |_| Ok(()))?;
    Ok(0)
}
