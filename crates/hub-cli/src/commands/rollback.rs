use super::{eject, Session};
use hub_core::{
    state::{AppliedSnapshot, RuntimeSpec, Store},
    Error, HostPaths,
};
use hub_secrets::FileSecretStore;

pub fn command(paths: &HostPaths, args: &clap::ArgMatches) -> Result<u8, Error> {
    let tx = args.get_one::<String>("tx").cloned();
    let confirmed = args.get_flag("confirm-plaintext");
    if args
        .get_one::<String>("secrets")
        .is_some_and(|s| s == "materialize-plaintext")
    {
        if !eject::confirm(confirmed) {
            return Ok(2);
        }
        return execute(
            paths,
            tx,
            false,
            None,
            Some(args.get_flag("antigravity-inherit-env")),
        );
    }
    if confirmed || args.get_flag("antigravity-inherit-env") {
        eprintln!("Select --secrets materialize-plaintext to restore stored credentials.");
        return Ok(2);
    }
    run(
        paths,
        tx,
        args.get_flag("prune"),
        args.get_one::<String>("recover").map(|s| s == "applied"),
    )
}

pub fn run(
    paths: &HostPaths,
    tx: Option<String>,
    prune: bool,
    recovery: Option<bool>,
) -> Result<u8, Error> {
    execute(paths, tx, prune, recovery, None)
}

fn execute(
    paths: &HostPaths,
    tx: Option<String>,
    prune: bool,
    recovery: Option<bool>,
    materialize: Option<bool>,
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
        if !applied {
            super::retire_aborted(paths, &mut store, &tx)?;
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
    restore(paths, store, tx, materialize, &mut Default::default())
}

pub(super) fn restore(
    paths: &HostPaths,
    mut store: Store<'_>,
    tx: Option<String>,
    materialize: Option<bool>,
    report: &mut hub_server::dto::Review,
) -> Result<u8, Error> {
    let active = &store.ledger.active;
    let tx = tx
        .or_else(|| active.last().cloned())
        .filter(|id| active.contains(id))
        .ok_or(Error::UnknownTransaction)?;
    report.transactions.push(tx.clone());
    let journal = store.journal(&tx)?;
    if let Some(change) = &journal.skills {
        if materialize.is_some() {
            return Err(Error::InvalidState);
        }
        if !journal.matches_skill_owner(&store.ledger.skills, true) {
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
    if materialize.is_some() && !file.edits.values().any(|e| !e.secret_refs.is_empty()) {
        eprintln!("No plaintext takeover to restore in this transaction.");
        return Ok(2);
    }
    store.check_rollback_history(&tx, file)?;
    let mut session = Session::open(paths, &mut store, super::adapter_for(file.harness)?)?;
    if file.edits.is_empty() {
        session.rewrite = false;
    } else {
        for notice in &session.notices {
            eprintln!("{notice}");
        }
    }
    let forward = hub_core::eject::verified_postimages(&journal, &session.entries)?;
    let mut plan = session
        .adapter
        .target(session.path.clone(), &session.entries, &session.ownership)
        .rollback(&forward)?;
    session.adapter.check_managed(&plan.patch)?;
    if journal.is_detach() {
        // Only the verified preimage may contain live credentials. The
        // managed inverse has already passed strict journal validation.
        session.native_install = Some(eject::Install::inverse(
            &plan.patch,
            &journal.runtime_before,
        )?);
    } else if plan.unsafe_for_backup() {
        // Validate the placeholder inverse before resolving any stored values.
        return Err(Error::UnsafeJournal);
    }
    if let Some(inherit) = materialize {
        let mut install = eject::Install::new(true);
        install.placeholders = Some(plan.patch.clone());
        let files = FileSecretStore::under_lock(paths, store.lock());
        for (key, edit) in &mut plan.patch.edits {
            if file.edits[key].secret_refs.is_empty() {
                continue;
            }
            hub_core::eject::restore_backup(
                &journal,
                key,
                edit.new.as_mut().ok_or(Error::InvalidState)?,
                inherit,
                |uri| eject::stored(&files, uri),
            )?;
        }
        eject::environment_warning();
        session.native_install = Some(install);
    }
    if !journal.is_detach() {
        print!("{}", session.adapter.diff(&session.entries, &plan.patch)?);
    }
    session.check_version(&plan.patch, &mut Default::default())?;
    if let Some(install) = &session.native_install {
        install.render(&session, session.raw.as_deref(), &plan.patch)?;
    } else {
        session.validate_patch(&plan.patch)?;
    }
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
    if materialize.is_some() {
        session.preflight_plaintext()?;
    }
    report
        .harnesses
        .push(super::review::summary(&session, &plan.patch, true));
    session.commit(&mut store, &tx, true, &plan.patch, plan.reload)?;
    println!("Rolled back transaction {tx}");
    Ok(0)
}
