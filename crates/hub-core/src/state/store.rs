use super::{canonical_hash, Entries, FilePatch, Journal, Ledger, Pending};
use crate::{
    fs::{CasFileWriter, ProcessLock},
    permissions::{assert_private_file, platform},
    Error, HostPaths,
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub struct Retention {
    pub count: usize,
    pub age: Duration,
}

impl Default for Retention {
    fn default() -> Self {
        Self {
            count: 20,
            age: Duration::from_secs(30 * 86400),
        }
    }
}

/// Keep the exclusive lock across planning, journal creation, harness CAS,
/// ledger commit and retention. Also compare the actual ledger bytes on CAS.
pub struct Store<'a> {
    paths: &'a HostPaths,
    lock: ProcessLock,
    original: Option<Vec<u8>>,
    pub ledger: Ledger,
}

fn journal_path(tx: &str) -> Result<PathBuf, Error> {
    crate::config::validate_id(tx).map_err(|_| Error::UnknownTransaction)?;
    Ok(Path::new("backups").join(format!("{tx}.journal.json")))
}

fn read(paths: &HostPaths, relative: &Path) -> Result<Option<Vec<u8>>, Error> {
    let path = paths.runtime_destination(relative)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    assert_private_file(&path)?;
    Ok(Some(fs::read(path)?))
}

impl<'a> Store<'a> {
    pub fn open(paths: &'a HostPaths) -> Result<Self, Error> {
        let lock = ProcessLock::lock(paths)?;
        let original = read(paths, Path::new("state.json"))?;
        let mut ledger: Ledger = original
            .as_deref()
            .map(serde_json::from_slice)
            .transpose()
            .map_err(|_| Error::InvalidState)?
            .unwrap_or_default();
        // Older pending inverses predate the explicit absence list. Recover
        // their ownership-only preconditions from the durable ledger images.
        if let Some(pending) = ledger
            .pending
            .as_mut()
            .filter(|p| p.rollback && p.require_absent.is_empty())
        {
            let current = ledger.targets.get(&pending.path);
            pending.require_absent = pending
                .after
                .keys
                .keys()
                .filter(|key| {
                    !pending.expected.contains_key(*key)
                        && !current.is_some_and(|o| o.keys.contains_key(*key))
                })
                .cloned()
                .collect();
        }
        Ok(Self {
            paths,
            lock,
            original,
            ledger,
        })
    }

    pub fn lock(&self) -> &ProcessLock {
        &self.lock
    }

    pub fn save(&mut self) -> Result<(), Error> {
        let bytes = serde_json::to_vec_pretty(&self.ledger).map_err(|_| Error::InvalidState)?;
        CasFileWriter::update_data(self.paths, Path::new("state.json"), |current| {
            if current != self.original.as_deref() {
                return Err(Error::ConcurrentWrite);
            }
            Ok(bytes.clone())
        })?;
        self.original = Some(bytes);
        Ok(())
    }

    /// Persist both images before replacement. Only unambiguous transitions
    /// of already owned keys can be completed automatically after a crash.
    pub fn begin(
        &mut self,
        tx: &str,
        rollback: bool,
        patch: &FilePatch,
        mutable: &[&str],
    ) -> Result<(), Error> {
        if self.ledger.pending.is_some() {
            return Err(Error::InvalidState);
        }
        self.ledger.pending = Some(Pending {
            tx_id: tx.to_owned(),
            rollback,
            path: patch.path.clone(),
            after: patch.after.clone(),
            require_absent: patch.required_absences().cloned().collect(),
            previous: patch
                .edits
                .iter()
                .map(|(k, e)| {
                    (
                        k.clone(),
                        e.previous.as_ref().map(|v| canonical_hash(v, mutable)),
                    )
                })
                .collect(),
            expected: patch
                .edits
                .iter()
                .map(|(k, e)| {
                    (
                        k.clone(),
                        e.new.as_ref().map(|v| canonical_hash(v, mutable)),
                    )
                })
                .collect(),
        });
        self.save()
    }

    pub fn recover(
        &mut self,
        path: &Path,
        entries: &Entries,
        mutable: &[&str],
        persist: bool,
    ) -> Result<(), Error> {
        let Some(pending) = self.ledger.pending.as_ref() else {
            return Ok(());
        };
        crate::config::validate_id(&pending.tx_id).map_err(|_| Error::InvalidState)?;
        if pending.path != path {
            return Err(Error::PathChanged);
        }
        if pending
            .require_absent
            .iter()
            .any(|key| entries.contains_key(key))
        {
            return Err(Error::RecoveryRequired(pending.tx_id.clone()));
        }
        let matches = |(key, hash): (&String, &Option<String>)| {
            entries.get(key).map(|v| canonical_hash(v, mutable)) == *hash
                && !entries
                    .keys()
                    .any(|k| k != key && k.eq_ignore_ascii_case(key))
        };
        let complete = pending.previous.keys().eq(pending.expected.keys());
        let before = complete && pending.previous.iter().all(matches);
        let after = complete && pending.expected.iter().all(matches);
        let ownership = self.ledger.targets.get(path);
        let first_claim = pending.expected.iter().any(|(key, value)| {
            value.is_some() && !ownership.is_some_and(|o| o.keys.contains_key(key))
        });
        // The same bytes may be another writer's work. A mixed result,
        // identical takeover, or unknown first claim needs confirmation.
        match (before, after) {
            (true, false) => self.finish(false, persist),
            (false, true) if !first_claim => self.finish(true, persist),
            _ => Err(Error::RecoveryRequired(pending.tx_id.clone())),
        }
    }

    /// Explicit confirmation changes only the ledger, never live entries.
    pub fn confirm(
        &mut self,
        path: &Path,
        tx: &str,
        applied: bool,
        validate: impl FnOnce(&std::collections::BTreeSet<String>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let pending = self
            .ledger
            .pending
            .as_ref()
            .ok_or(Error::UnknownTransaction)?;
        if pending.tx_id != tx || pending.path != path {
            return Err(Error::UnknownTransaction);
        }
        let journal = self.journal(tx)?;
        if !matches!(journal.files.as_slice(), [file] if file.path == path) {
            return Err(Error::InvalidState);
        }
        if applied && !pending.require_absent.is_empty() {
            validate(&pending.require_absent)?;
        }
        self.finish(applied, true)
    }

    pub fn finish(&mut self, applied: bool, persist: bool) -> Result<(), Error> {
        let pending = self.ledger.pending.take().ok_or(Error::InvalidState)?;
        if applied {
            self.ledger.targets.insert(pending.path, pending.after);
            if pending.rollback {
                self.ledger.active.retain(|id| *id != pending.tx_id);
            } else {
                self.ledger.active.push(pending.tx_id.clone());
            }
        }
        if persist {
            self.save()?;
            if !applied && !pending.rollback {
                self.discard_attempt(&pending.tx_id)?;
            }
        }
        Ok(())
    }

    fn discard_attempt(&self, tx: &str) -> Result<(), Error> {
        if self.ledger.active.iter().any(|id| id == tx) {
            return Err(Error::InvalidState);
        }
        let path = self.paths.runtime_destination(&journal_path(tx)?)?;
        if !path.try_exists()? {
            return Ok(());
        }
        let dir = path.parent().ok_or(Error::InvalidDestination)?;
        let name = path.file_name().ok_or(Error::InvalidDestination)?;
        let parent = platform::Parent::pin(dir)?;
        let file = parent.target(name, false)?;
        platform::verify_private(&file)?;
        let id = platform::file_identity(&file)?;
        self.journal(tx)?;
        parent.verify(dir)?;
        if !parent.remove(name, id)? {
            return Err(Error::PathChanged);
        }
        Ok(())
    }

    pub fn record(&self, journal: &Journal) -> Result<(), Error> {
        journal.validate()?;
        self.paths.create_backups()?;
        CasFileWriter::update_data(self.paths, &journal_path(&journal.tx_id)?, |old| {
            if old.is_some() {
                return Err(Error::ConcurrentWrite);
            }
            serde_json::to_vec_pretty(journal).map_err(|_| Error::InvalidState)
        })
    }

    pub fn journal(&self, tx: &str) -> Result<Journal, Error> {
        let raw = read(self.paths, &journal_path(tx)?)?.ok_or(Error::UnknownTransaction)?;
        let journal: Journal = serde_json::from_slice(&raw).map_err(|_| Error::InvalidState)?;
        if journal.tx_id != tx {
            return Err(Error::InvalidState);
        }
        journal.validate()?;
        Ok(journal)
    }

    /// The hook removes secret://backup/<tx>/... and must be idempotent.
    /// A failed hook leaves the journal available for a retry.
    pub fn prune(
        &mut self,
        retention: Retention,
        mut remove_secrets: impl FnMut(&str) -> Result<(), Error>,
    ) -> Result<usize, Error> {
        if self.ledger.pending.is_some() {
            return Err(Error::InvalidState);
        }
        let dir = self.paths.destination(Path::new("backups"))?;
        if dir != self.paths.data_dir().join("backups") {
            return Err(Error::InvalidDestination);
        }
        if !dir.try_exists()? {
            return Ok(0);
        }
        let parent = platform::Parent::pin(&dir)?;
        let mut journals = Vec::new();
        for name in parent.names()? {
            let Some(tx) = name.to_str().and_then(|s| s.strip_suffix(".journal.json")) else {
                continue;
            };
            if crate::config::validate_id(tx).is_err() {
                continue;
            }
            let file = parent.target(&name, false)?;
            let id = platform::file_identity(&file)?;
            let created = self.journal(tx)?.created_at;
            let modified = file
                .metadata()?
                .modified()?
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            journals.push((created.min(modified), tx.to_owned(), name, id));
        }
        // A crash between journal creation and begin, or between ledger
        // cleanup and unlink, must never evict a usable inverse.
        journals.sort_by(|a, b| {
            (self.ledger.active.contains(&b.1), b.0, &b.1).cmp(&(
                self.ledger.active.contains(&a.1),
                a.0,
                &a.1,
            ))
        });
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::InvalidState)?
            .as_secs();
        let mut count = 0;
        for (index, (stamp, tx, name, id)) in journals.into_iter().enumerate() {
            if index < retention.count && now.saturating_sub(stamp) <= retention.age.as_secs() {
                continue;
            }
            parent.verify(&dir)?;
            if !parent.matches(&name, id)? {
                return Err(Error::PathChanged);
            }
            if self.ledger.active.contains(&tx) {
                self.ledger.active.retain(|s| s != &tx);
                self.save()?;
            }
            remove_secrets(&tx)?;
            parent.verify(&dir)?;
            if !parent.remove(&name, id)? {
                return Err(Error::PathChanged);
            }
            count += 1;
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupted_owned_update_recovers_from_distinct_images() {
        use crate::state::{Edit, HarnessId, Ownership};
        let temp = crate::private_tempdir();
        let paths = HostPaths::resolve(&crate::HostEnv::isolated(temp.path())).unwrap();
        let path = paths
            .harness_destination(&temp.path().join(".claude.json"))
            .unwrap();
        let new = serde_json::json!({"command":"fixture"});
        let old = serde_json::json!({"command":"old"});
        let mut owner = Ownership::default();
        owner.keys.insert(
            "demo".into(),
            crate::state::Owner {
                sha256: canonical_hash(&old, &[]),
                last_tx: "old".into(),
            },
        );
        let mut store = Store::open(&paths).unwrap();
        store.ledger.targets.insert(path.clone(), owner.clone());
        store.save().unwrap();
        drop(store);
        let patch = FilePatch {
            harness: HarnessId::Claude,
            path: path.clone(),
            before: owner.clone(),
            after: owner,
            codex_layout: None,
            edits: [(
                "demo".to_string(),
                Edit {
                    previous: Some(old.clone()),
                    new: Some(new.clone()),
                    secret_refs: vec![],
                },
            )]
            .into(),
        };
        for applied in [false, true] {
            Store::open(&paths)
                .unwrap()
                .begin("test", false, &patch, &[])
                .unwrap();
            let entries = if applied {
                Entries::from([("demo".into(), new.clone())])
            } else {
                Entries::from([("demo".into(), old.clone())])
            };
            Store::open(&paths)
                .unwrap()
                .recover(&path, &entries, &[], true)
                .unwrap();
            let store = Store::open(&paths).unwrap();
            assert!(store.ledger.pending.is_none());
            assert_eq!(store.ledger.active.len(), usize::from(applied));
        }
    }

    #[test]
    fn journal_references_cannot_cross_transactions_or_servers() {
        use crate::state::{BackupSecretUri, Edit, HarnessId, Ownership};
        let temp = crate::private_tempdir();
        let paths = HostPaths::resolve(&crate::HostEnv::isolated(temp.path())).unwrap();
        let store = Store::open(&paths).unwrap();
        let mut journal = Journal::new(vec![]).unwrap();
        let uri = BackupSecretUri::new(&journal.tx_id, HarnessId::Claude, "demo", "KEY").unwrap();
        let edit = Edit {
            previous: None,
            new: None,
            secret_refs: vec![uri],
        };
        journal.files.push(FilePatch {
            harness: HarnessId::Claude,
            path: paths
                .harness_destination(&temp.path().join(".claude.json"))
                .unwrap(),
            edits: [("demo".into(), edit)].into(),
            before: Ownership::default(),
            after: Ownership::default(),
            codex_layout: None,
        });
        store.record(&journal).unwrap();
        let mut read = store.journal(&journal.tx_id).unwrap();
        let reference = &read.files[0].edits["demo"].secret_refs[0];
        assert_eq!(
            reference.as_str(),
            format!("secret://backup/{}/claude/demo/KEY", journal.tx_id)
        );
        read.tx_id = "other".into();
        assert!(matches!(store.record(&read), Err(Error::UnsafeJournal)));
        let mut patch = journal.files.pop().unwrap();
        let edit = patch.edits.remove("demo").unwrap();
        patch.edits.insert("other".into(), edit);
        journal.files.push(patch);
        assert!(matches!(store.record(&journal), Err(Error::UnsafeJournal)));
    }

    #[test]
    fn expires_by_count_and_age() {
        let temp = crate::private_tempdir();
        let paths = HostPaths::resolve(&crate::HostEnv::isolated(temp.path())).unwrap();
        let mut store = Store::open(&paths).unwrap();
        for i in 0..22 {
            let mut journal = Journal::new(vec![]).unwrap();
            journal.tx_id = format!("tx-{i:02}");
            store.record(&journal).unwrap();
        }
        let mut removed = vec![];
        let mut hook = |id: &str| {
            removed.push(id.to_owned());
            Ok(())
        };
        assert_eq!(store.prune(Retention::default(), &mut hook).unwrap(), 2);
        let mut expired = Journal::new(vec![]).unwrap();
        expired.created_at = 1;
        store.record(&expired).unwrap();
        assert_eq!(
            store
                .prune(
                    Retention {
                        count: 50,
                        ..Retention::default()
                    },
                    hook
                )
                .unwrap(),
            1
        );
        assert_eq!(removed, ["tx-01", "tx-00", &expired.tx_id]);
    }
}
