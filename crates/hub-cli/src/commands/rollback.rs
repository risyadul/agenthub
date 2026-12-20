use super::Session;
use hub_core::{
    state::{AppliedSnapshot, RuntimeSpec, Store},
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
            hub_adapters::skills::recover(paths, &mut store, &tx, applied)?;
            println!("Recovered skill transaction {tx}.");
            return Ok(0);
        }
        let adapter =
            super::adapter_for(store.pending_harness()?.ok_or(Error::UnknownTransaction)?)?;
        let path = adapter.target_path(paths)?;
        store.confirm(&path, &tx, applied, |absent| {
            adapter.check_absence(paths, &path, absent)
        })?;
        if store.ledger.retiring.contains(&tx) {
            super::prune(paths, &mut store)?;
        }
        println!("Confirmed transaction {tx}. Harness unchanged.");
        return Ok(0);
    }
    let mut store = super::open_store(paths, true)?;
    if prune {
        let count = super::prune(paths, &mut store)?;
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
        store.check_skill_history(&tx)?;
        let plan = hub_adapters::skills::inverse(paths, &change.after, &change.before, &tx)?;
        super::check_skill_versions(&change.after, &change.before, &mut Default::default())?;
        for line in &plan.diff {
            println!("{line}")
        }
        hub_adapters::skills::commit(paths, &mut store, &journal, true)?;
        println!("Rolled back skill transaction {tx}");
        return Ok(0);
    }
    let [file] = journal.files.as_slice() else {
        return Err(Error::InvalidState);
    };
    store.check_rollback_history(&tx, file)?;
    let mut session = Session::open(paths, &mut store, super::adapter_for(file.harness)?)?;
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
    let mut snapshot = match AppliedSnapshot::load(paths, store.lock())? {
        Some(snapshot) => snapshot,
        None if store.ledger.snapshot_required => return Err(Error::InvalidState),
        None => AppliedSnapshot::from_owned(paths, &session.entries, &plan.patch)?,
    };
    let mut runtime = snapshot.runtime(file.harness);
    let mut prior = journal.runtime_before;
    for (key, edit) in &plan.patch.edits {
        if plan.patch.after.keys.contains_key(key) {
            let spec = match prior.remove(key) {
                Some(spec) => spec,
                None => RuntimeSpec::from_legacy(
                    edit.new.as_ref().ok_or(Error::InvalidState)?,
                    &plan.patch.after.keys[key],
                    file.harness,
                )?,
            };
            runtime.insert(key.clone(), spec);
        } else {
            runtime.remove(key);
        }
    }
    for (key, spec) in prior {
        if plan.patch.after.keys.contains_key(&key) {
            runtime.insert(key, spec);
        }
    }
    snapshot.replace_runtime(file.harness, runtime);
    session.snapshot = Some(snapshot);
    session.commit(&mut store, &tx, true, &plan.patch, plan.reload)?;
    println!("Rolled back transaction {tx}");
    Ok(0)
}
