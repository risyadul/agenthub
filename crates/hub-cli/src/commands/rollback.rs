use super::Session;
use hub_adapters::{ClaudeAdapter, HarnessAdapter};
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
        let path = ClaudeAdapter.target_path(paths)?;
        store.confirm(&path, &tx, applied, |absent| {
            ClaudeAdapter.check_absence(paths, &path, absent)
        })?;
        println!("Confirmed transaction {tx}. Harness unchanged.");
        return Ok(0);
    }
    if prune {
        let mut store = Store::open(paths)?;
        let count = store.prune(Retention::default(), |_| Ok(()))?;
        println!("Pruned {count} transactions.");
        return Ok(0);
    }
    let mut session = Session::open(paths, Store::open(paths)?, true)?;
    let active = &session.store.ledger.active;
    let tx = tx
        .or_else(|| active.last().cloned())
        .filter(|id| active.contains(id))
        .ok_or(Error::UnknownTransaction)?;
    let journal = session.store.journal(&tx)?;
    let [file] = journal.files.as_slice() else {
        return Err(Error::InvalidState);
    };
    // A deletion has no live owner. Check chronological history as well,
    // including later deletions under a different spelling of this name.
    let touched = file.touched_names();
    for newer in active.iter().rev().take_while(|id| **id != tx) {
        let journal = session.store.journal(newer)?;
        if journal.files.iter().any(|other| {
            other.path == file.path
                && other.harness == file.harness
                && !other.touched_names().is_disjoint(&touched)
        }) {
            return Err(Error::StaleTransaction);
        }
    }
    let plan = session
        .adapter
        .target(session.path.clone(), &session.entries, &session.ownership)
        .rollback(file)?;
    print!("{}", session.adapter.diff(&session.entries, &plan.patch)?);
    if plan.unsafe_for_backup() {
        return Err(Error::UnsafeJournal);
    }
    session.check_version(&plan.patch)?;
    session.commit(&tx, true, &plan.patch, plan.reload)?;
    println!("Rolled back transaction {tx}");
    Ok(0)
}
