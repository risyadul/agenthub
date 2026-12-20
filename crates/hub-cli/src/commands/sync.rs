use super::Session;
use hub_core::{
    config::validate_id,
    fs::cas_writer::sweep_stale,
    planner::{DisplayNames, Resolution},
    state::{Journal, Retention},
    Error, HostPaths,
};
use std::collections::BTreeMap;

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
    let mut store = super::open_store(paths, !dry)?;
    let mut plans = Session::plans(paths, &mut store, &choices)?;
    for (session, _) in &plans {
        for notice in &session.notices {
            eprintln!("{notice}");
        }
    }
    if !dry {
        // The store holds the process lock. Revalidate all paths before
        // sweeping any of them. A first sync can have no Codex home yet.
        let backups = paths.destination(std::path::Path::new("backups"))?;
        if backups != paths.data_dir().join("backups") {
            return Err(Error::PathChanged);
        }
        let mut directories =
            std::collections::BTreeSet::from([paths.data_dir(), backups.as_path()]);
        for (session, _) in &plans {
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
    // Preflight every destination before recording the first transaction.
    for (session, plan) in &mut plans {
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
    }
    let changed = plans.iter().any(|(s, plan)| s.rewrite || plan.changed());
    if dry {
        return Ok(if changed { 2 } else { 0 });
    }
    for (session, plan) in plans {
        if !plan.changed() {
            if session.rewrite {
                // A format migration has no inverse entry edits and should
                // not consume a slot in the rollback window.
                session
                    .adapter
                    .apply_with_rewrite(paths, store.lock(), &plan.patch, true)?;
                println!(
                    "Rewrote {} configuration as strict JSON.",
                    session.adapter.id().name()
                );
            }
            continue;
        }
        let journal = Journal::new(vec![plan.patch])?;
        store.record(&journal)?;
        session.commit(
            &mut store,
            &journal.tx_id,
            false,
            &journal.files[0],
            plan.reload,
        )?;
        println!("Applied transaction {}", journal.tx_id);
    }
    if !changed {
        println!("Already in sync.");
    }
    store.save_upgrade()?;
    store.prune(Retention::default(), |_| Ok(()))?;
    Ok(0)
}
