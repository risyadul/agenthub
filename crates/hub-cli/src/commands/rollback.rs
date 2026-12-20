use super::Session;
use hub_core::{
    state::{Retention, Store},
    Error, HostPaths,
};

pub fn run(
    paths: &HostPaths,
    tx: Option<String>,
    prune: bool,
    recovery: Option<bool>,
) -> Result<u8, Error> {
    if let Some(applied) = recovery {
        hub_adapters::skills::guard_mounts(paths)?;
        let mut store = Store::open(paths)?;
        let tx = tx.ok_or(Error::UnknownTransaction)?;
        if store.ledger.pending_skills.is_some() {
            store.finish_skills(&tx, applied)?;
            println!("Confirmed skill transaction {tx}. Harness unchanged.");
            return Ok(0);
        }
        let adapter =
            super::adapter_for(store.pending_harness()?.ok_or(Error::UnknownTransaction)?)?;
        let path = adapter.target_path(paths)?;
        store.confirm(&path, &tx, applied, |absent| {
            adapter.check_absence(paths, &path, absent)
        })?;
        println!("Confirmed transaction {tx}. Harness unchanged.");
        return Ok(0);
    }
    let mut store = super::open_store(paths, true)?;
    if prune {
        let count = store.prune(Retention::default(), |_| Ok(()))?;
        println!("Pruned {count} transactions.");
        return Ok(0);
    }
    let active = &store.ledger.active;
    let tx = tx
        .or_else(|| active.last().cloned())
        .filter(|id| active.contains(id))
        .ok_or(Error::UnknownTransaction)?;
    let journal = store.journal(&tx)?;
    if let Some(change) = &journal.skills {
        if change.after != store.ledger.skills {
            return Err(Error::StaleTransaction);
        }
        for newer in active.iter().rev().take_while(|id| **id != tx) {
            if store.journal(newer)?.skills.is_some() {
                return Err(Error::StaleTransaction);
            }
        }
        let plan = hub_adapters::skills::inverse(paths, &change.after, &change.before, &tx)?;
        super::check_skill_versions(&change.after, &change.before, &mut Default::default())?;
        for line in &plan.diff {
            println!("{line}")
        }
        store.begin_skills(&journal, true)?;
        hub_adapters::skills::apply(paths, &change.after, &plan, &tx, true)?;
        store.finish_skills(&tx, true)?;
        println!("Rolled back skill transaction {tx}");
        return Ok(0);
    }
    let [file] = journal.files.as_slice() else {
        return Err(Error::InvalidState);
    };
    store.check_rollback_history(&tx, file)?;
    let session = Session::open(paths, &mut store, super::adapter_for(file.harness)?)?;
    for notice in &session.notices {
        eprintln!("{notice}");
    }
    let plan = session
        .adapter
        .target(session.path.clone(), &session.entries, &session.ownership)
        .rollback(file)?;
    session.adapter.check_managed(&plan.patch)?;
    print!("{}", session.adapter.diff(&session.entries, &plan.patch)?);
    if plan.unsafe_for_backup() {
        return Err(Error::UnsafeJournal);
    }
    session.check_version(&plan.patch, &mut Default::default())?;
    session.validate_patch(&plan.patch)?;
    session.commit(&mut store, &tx, true, &plan.patch, plan.reload)?;
    println!("Rolled back transaction {tx}");
    Ok(0)
}
