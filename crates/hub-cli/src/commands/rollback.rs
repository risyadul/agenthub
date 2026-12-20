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
        let mut store = Store::open(paths)?;
        let tx = tx.ok_or(Error::UnknownTransaction)?;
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
    let [file] = journal.files.as_slice() else {
        return Err(Error::InvalidState);
    };
    // A deletion has no live owner. Check chronological history as well,
    // including later deletions under a different spelling of this name.
    let touched = file.touched_names();
    for newer in active.iter().rev().take_while(|id| **id != tx) {
        let journal = store.journal(newer)?;
        if journal.files.iter().any(|other| {
            other.path == file.path
                && other.harness == file.harness
                && !other.touched_names().is_disjoint(&touched)
        }) {
            return Err(Error::StaleTransaction);
        }
    }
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
