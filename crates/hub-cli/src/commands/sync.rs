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
    let Some(mut session) = Session::enabled(paths, !dry)? else {
        println!("Claude Code is disabled.");
        return Ok(0);
    };
    if !dry {
        // Session holds the process lock. Only visit the resolved harness
        // parent and direct runtime directories that can contain CAS files.
        let backups = paths.destination(std::path::Path::new("backups"))?;
        if backups != paths.data_dir().join("backups")
            || session.adapter.target_path(paths)? != session.path
        {
            return Err(Error::PathChanged);
        }
        sweep_stale(session.path.parent().ok_or(Error::InvalidDestination)?)?;
        sweep_stale(paths.data_dir())?;
        if backups.try_exists()? {
            sweep_stale(&backups)?;
        }
    }
    let plan = session.plan(&choices)?;
    if !plan.collisions.is_empty() {
        let names = DisplayNames::new(&session.entries, &plan.patch, &plan.collisions);
        for collision in &plan.collisions {
            let labels = names.collision(collision);
            let source = if validate_id(labels.source).is_ok() {
                labels.source
            } else {
                "SERVER"
            };
            eprintln!(
                "{labels}. Use --collision {source}=rename:ALIAS or --collision {source}=exclude. \
                 To replace the entry named {source}, use --collision {source}=takeover."
            );
        }
        return Ok(2);
    }
    print!("{}", session.adapter.diff(&session.entries, &plan.patch)?);
    if plan.unsafe_for_backup() {
        if dry {
            eprintln!("{}", Error::UnsafeJournal);
            return Ok(2);
        }
        return Err(Error::UnsafeJournal);
    }
    session.check_version(&plan.patch)?;
    if dry {
        return Ok(if plan.changed() { 2 } else { 0 });
    }
    if plan.changed() {
        let journal = Journal::new(vec![plan.patch])?;
        session.store.record(&journal)?;
        session.commit(&journal.tx_id, false, &journal.files[0], plan.reload)?;
        println!("Applied transaction {}", journal.tx_id);
    } else {
        println!("Already in sync.");
    }
    session.store.prune(Retention::default(), |_| Ok(()))?;
    Ok(0)
}
