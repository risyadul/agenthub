use super::Session;
use hub_core::{
    state::{Retention, Store},
    Error, HostPaths,
};

pub fn run(paths: &HostPaths, tx: Option<String>, prune: bool) -> Result<u8, Error> {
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
