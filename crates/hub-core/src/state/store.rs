use super::{
    canonical_hash, AppliedSnapshot, Entries, FilePatch, HarnessId, Journal, Ledger, Ownership,
    Pending,
};
use crate::{
    fs::{CasFileWriter, ProcessLock},
    permissions::{assert_private_file, platform},
    Error, HostPaths,
};
use serde::{
    de::{DeserializeOwned, IgnoredAny},
    Deserialize,
};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    io::{self, BufReader, Read, Write},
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
    // A landed intent can be newer than the published runtime. Keep
    // its validated snapshot in memory until the ledger is committed.
    preview_snapshot: Option<AppliedSnapshot>,
    pub ledger: Ledger,
    dirty: bool,
    discard_on_save: Option<String>,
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

// Recovery and retention need only transaction identity, never the entry
// values. Stream past edits without loading or admitting them for replay.
#[derive(Deserialize)]
struct JournalHeader<F, S = IgnoredAny> {
    tx_id: String,
    created_at: u64,
    files: F,
    skills: Option<S>,
}

#[derive(Deserialize)]
struct Cleanup {
    before: CopyInventory,
    after: CopyInventory,
}
#[derive(Deserialize)]
struct CopyInventory {
    links: BTreeMap<HarnessId, BTreeMap<String, CopyMetadata>>,
}
#[derive(Deserialize)]
struct CopyMetadata {
    tier: crate::skills::linker::Tier,
}

#[derive(Deserialize)]
struct JournalTarget {
    harness: HarnessId,
    path: PathBuf,
}

// Only the edit names and ownership changes matter for stale inverses.
// Ignore the entry payloads and layout, including for the same target.
#[derive(Deserialize)]
struct HistoryMetadata {
    path: PathBuf,
    harness: HarnessId,
    edits: BTreeMap<String, IgnoredAny>,
    before: Ownership,
    after: Ownership,
}

// Bound allocations even when an embedded ID, path or map key is hostile.
// The extra byte detects growth after stat, including trailing whitespace.
const MAX_JOURNAL_BYTES: u64 = 8 * 1024 * 1024;

struct JournalBuffer(Vec<u8>);

impl Write for JournalBuffer {
    fn write(&mut self, chunk: &[u8]) -> io::Result<usize> {
        let remaining = MAX_JOURNAL_BYTES as usize - self.0.len();
        if chunk.len() > remaining {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        // Avoid doubling a nearly full buffer for a small closing delimiter.
        if self.0.capacity() > MAX_JOURNAL_BYTES as usize / 2
            && self.0.len() + chunk.len() > self.0.capacity()
        {
            self.0.reserve_exact(remaining);
        }
        self.0.extend_from_slice(chunk);
        Ok(chunk.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode_journal(journal: &Journal) -> Result<Vec<u8>, Error> {
    journal.validate()?;
    encode_bounded(journal)
}
fn encode_bounded(value: &impl serde::Serialize) -> Result<Vec<u8>, Error> {
    let mut output = JournalBuffer(Vec::new());
    serde_json::to_writer_pretty(&mut output, value).map_err(|err| match err.io_error_kind() {
        Some(io::ErrorKind::FileTooLarge) => Error::JournalTooLarge,
        _ => Error::InvalidState,
    })?;
    Ok(output.0)
}

/// Own the exact journal and bytes checked in preflight. Neither can be
/// changed or assigned another transaction ID before the CAS write.
pub struct PreparedJournal {
    journal: Journal,
    bytes: Vec<u8>,
}

impl PreparedJournal {
    pub fn tx_id(&self) -> &str {
        &self.journal.tx_id
    }
}

impl Journal {
    pub fn check_size(&self) -> Result<(), Error> {
        encode_journal(self).map(drop)
    }
    pub fn prepare(self) -> Result<PreparedJournal, Error> {
        let bytes = encode_journal(&self)?;
        Ok(PreparedJournal {
            journal: self,
            bytes,
        })
    }
}

fn retention_id(name: &OsStr) -> Option<&str> {
    let tx = name.to_str()?.strip_suffix(".journal.json")?;
    crate::config::validate_id(tx).ok()?;
    Some(tx)
}

fn check_journal_size(file: &fs::File) -> Result<(), Error> {
    platform::verify_private(file)?;
    if file.metadata()?.len() > MAX_JOURNAL_BYTES {
        return Err(Error::JournalTooLarge);
    }
    Ok(())
}

fn read_journal<T: DeserializeOwned>(file: &fs::File) -> Result<T, Error> {
    check_journal_size(file)?;
    let mut input = BufReader::new(file.take(MAX_JOURNAL_BYTES + 1));
    let value = serde_json::from_reader(&mut input).map_err(|_| Error::InvalidState)?;
    if input.get_ref().limit() == 0 {
        return Err(Error::JournalTooLarge);
    }
    Ok(value)
}

fn header<F: DeserializeOwned>(file: &fs::File, tx: &str) -> Result<JournalHeader<F>, Error> {
    let header: JournalHeader<F> = read_journal(file)?;
    if header.tx_id != tx {
        return Err(Error::InvalidState);
    }
    Ok(header)
}

// Classify a journal using only the metadata needed by the caller.
// Never admit a skill payload while verifying an MCP provenance chain.
fn history<T: DeserializeOwned>(paths: &HostPaths, tx: &str) -> Result<Option<T>, Error> {
    let path = paths.runtime_destination(&journal_path(tx)?)?;
    let file = platform::open_target(&path, false)?;
    let mut h = header::<Vec<T>>(&file, tx)?;
    match (h.files.len(), h.skills.is_some()) {
        (1, false) => Ok(h.files.pop()),
        (0, true) => Ok(None),
        _ => Err(Error::InvalidState),
    }
}

fn journal_target(paths: &HostPaths, tx: &str) -> Result<Option<JournalTarget>, Error> {
    let target = history::<JournalTarget>(paths, tx)?;
    if target.as_ref().is_some_and(|t| !t.path.is_absolute()) {
        return Err(Error::InvalidState);
    }
    Ok(target)
}

fn nonempty(owner: &Ownership) -> bool {
    !owner.keys.is_empty() || !owner.choices.is_empty()
}

// Both Claude and Codex wrote path-only ledgers. After all journals
// expire, recognize only their direct configuration names. Do not follow
// a current file link to assign an arbitrary historical destination.
fn direct_legacy_owner(paths: &HostPaths, path: &Path) -> Result<HarnessId, Error> {
    if path == crate::paths::resolved(paths.home()?, None)?.join(".claude.json") {
        return Ok(HarnessId::Claude);
    }
    if path == crate::paths::resolved(paths.codex_home()?, None)?.join("config.toml") {
        return Ok(HarnessId::Codex);
    }
    Err(Error::UnverifiedOwnership)
}

impl Ledger {
    fn read_for_preview(paths: &HostPaths) -> Result<(Option<Vec<u8>>, Self), Error> {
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
        if ledger.pending_skills.is_some()
            && (ledger.pending.is_some() || ledger.preparing.is_some())
        {
            return Err(Error::InvalidState);
        }
        // Never infer ownership of a backup prefix from ambiguous state.
        if ledger
            .preparing
            .as_ref()
            .is_some_and(|tx| ledger.pending.is_some() || ledger.retiring.contains(tx))
        {
            return Err(Error::InvalidState);
        }
        for tx in ledger.preparing.iter().chain(&ledger.retiring) {
            if crate::config::validate_id(tx).is_err()
                || ledger.active.contains(tx)
                || ledger
                    .pending_skills
                    .as_ref()
                    .is_some_and(|p| p.tx_id == *tx)
                || ledger
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.tx_id == *tx)
            {
                return Err(Error::InvalidState);
            }
        }
        Ok((original, ledger))
    }

    /// Load ownership without creating a process lock, repairing a journal,
    /// or persisting any inferred legacy harness bindings.
    pub fn preview(paths: &HostPaths) -> Result<Self, Error> {
        Self::read_for_preview(paths).map(|(_, ledger)| ledger)
    }

    pub fn project_ownership(
        &mut self,
        paths: &HostPaths,
        path: &Path,
        harness: HarnessId,
        entries: &Entries,
        mutable: &[&str],
    ) -> Result<Ownership, Error> {
        let Some(owner) = self.targets.get_mut(path) else {
            return Ok(Ownership::default());
        };
        if let Some(bound) = owner.harness {
            if bound != harness {
                return Err(Error::InvalidDestination);
            }
            return Ok(owner.clone());
        }
        if !nonempty(owner) {
            return Ok(owner.clone());
        }

        let mut retained = BTreeMap::new();
        let mut witnessed = false;
        for tx in &self.active {
            let Some(target) = journal_target(paths, tx)? else {
                if owner.keys.values().any(|k| &k.last_tx == tx) {
                    return Err(Error::UnverifiedOwnership);
                }
                continue;
            };
            if target.path == path {
                if target.harness != harness {
                    return Err(Error::UnverifiedOwnership);
                }
                witnessed = true;
            }
            retained.insert(tx.as_str(), target);
        }
        // Without keys, only a retained writer can attest to saved choices.
        if !witnessed && owner.keys.is_empty() {
            return Err(Error::UnverifiedOwnership);
        }
        let mut inferred = false;
        for key in owner.keys.values() {
            match retained.get(key.last_tx.as_str()) {
                Some(file) if file.path == path => (),
                Some(_) => return Err(Error::UnverifiedOwnership),
                None => inferred = true,
            }
        }
        // A current path is only a candidate. It may have been reused after
        // the old link was retired. Verify all keys before granting ownership.
        if (inferred && direct_legacy_owner(paths, path)? != harness)
            || !owner.drift(entries, mutable).is_empty()
        {
            return Err(Error::UnverifiedOwnership);
        }
        owner.harness = Some(harness);
        Ok(owner.clone())
    }
}

impl<'a> Store<'a> {
    pub fn open(paths: &'a HostPaths) -> Result<Self, Error> {
        paths.check_secret_paths()?;
        Self::load(paths, ProcessLock::lock(paths)?)
    }

    /// Read-only dashboard requests must not queue behind a transaction.
    pub fn try_open(paths: &'a HostPaths) -> Result<Self, Error> {
        paths.check_secret_paths()?;
        Self::load(paths, ProcessLock::try_lock(paths)?)
    }

    /// A fresh configuration can be previewed without creating process.lock.
    /// Never interpret an existing ledger without its corresponding lock.
    pub fn try_preview(paths: &'a HostPaths) -> Result<Option<Self>, Error> {
        paths.check_secret_paths()?;
        if let Some(lock) = ProcessLock::try_existing(paths)? {
            return Self::load(paths, lock).map(Some);
        }
        for file in ["state.json", "applied-mcp.json"] {
            if paths.runtime_destination(Path::new(file))?.try_exists()? {
                return Err(Error::LockBusy);
            }
        }
        Ok(None)
    }

    fn load(paths: &'a HostPaths, lock: ProcessLock) -> Result<Self, Error> {
        let (original, ledger) = Ledger::read_for_preview(paths)?;
        Ok(Self {
            dirty: false,
            discard_on_save: None,
            paths,
            lock,
            original,
            preview_snapshot: None,
            ledger,
        })
    }

    /// Resolve only the selected target. Unrelated path-only records must
    /// survive saves, retention and recovery without acquiring a harness.
    pub fn verified_ownership(
        &mut self,
        path: &Path,
        harness: HarnessId,
        entries: &Entries,
        mutable: &[&str],
    ) -> Result<Ownership, Error> {
        let unbound = self
            .ledger
            .targets
            .get(path)
            .is_some_and(|owner| owner.harness.is_none());
        let owner = self
            .ledger
            .project_ownership(self.paths, path, harness, entries, mutable)?;
        self.dirty |= unbound && owner.harness.is_some();
        Ok(owner)
    }

    /// Validate the pending transaction against both sides of the ledger
    /// before dispatching recovery, including a legacy unbound after-image.
    pub fn pending_harness(&mut self) -> Result<Option<HarnessId>, Error> {
        let Some(pending) = self.ledger.pending.as_mut() else {
            return Ok(None);
        };
        let target = journal_target(self.paths, &pending.tx_id)?.ok_or(Error::InvalidState)?;
        if pending.rollback != self.ledger.active.contains(&pending.tx_id)
            || target.path != pending.path
            || pending.after.harness.is_some_and(|id| id != target.harness)
            || self
                .ledger
                .targets
                .get(&pending.path)
                .and_then(|o| o.harness)
                .is_some_and(|id| id != target.harness)
        {
            return Err(Error::InvalidState);
        }
        if nonempty(&pending.after) {
            pending.after.harness = Some(target.harness);
        }
        Ok(Some(target.harness))
    }

    /// Persist in-memory recovery and ownership upgrades only after all
    /// targets have passed preflight, including on an otherwise clean sync.
    pub fn flush_changes(&mut self) -> Result<(), Error> {
        if self.dirty {
            self.save()?;
        }
        Ok(())
    }

    pub fn lock(&self) -> &ProcessLock {
        &self.lock
    }

    /// Use the same transaction for the runtime and the recovered ownership.
    pub fn applied_snapshot(&self) -> Result<Option<AppliedSnapshot>, Error> {
        match &self.preview_snapshot {
            Some(snapshot) => {
                // The intent supersedes the old bytes, but publication
                // still requires a private destination on writable recovery.
                self.paths.check_secret_paths()?;
                self.lock
                    .check_private_destination(self.paths, super::applied_snapshot::NAME)?;
                Ok(Some(snapshot.clone()))
            }
            None => AppliedSnapshot::load(self.paths, &self.lock),
        }
    }

    pub fn save(&mut self) -> Result<(), Error> {
        let bytes = serde_json::to_vec_pretty(&self.ledger).map_err(|_| Error::InvalidState)?;
        // Sync recovers in memory until every journal has passed preflight.
        // Publish the runtime before clearing its durable pending intent.
        if let Some(snapshot) = &self.preview_snapshot {
            snapshot.save(self.paths, &self.lock)?;
        }
        CasFileWriter::update_data(self.paths, Path::new("state.json"), |current| {
            if current != self.original.as_deref() {
                return Err(Error::ConcurrentWrite);
            }
            Ok(bytes.clone())
        })?;
        self.original = Some(bytes);
        self.preview_snapshot = None;
        self.dirty = false;
        if let Some(tx) = self.discard_on_save.take() {
            self.discard_attempt(&tx, || Ok(()))?;
        }
        #[cfg(feature = "cas-test-hooks")]
        if self
            .ledger
            .pending_skills
            .as_ref()
            .is_some_and(|p| p.in_flight.is_some())
        {
            crate::skills::fail_at("intent")?
        }
        Ok(())
    }

    /// Save intent before writing any credentials. The pending harness
    /// intent replaces this marker only after the journal is installed.
    pub fn prepare_backups(&mut self, tx: &str) -> Result<(), Error> {
        if self.ledger.pending.is_some()
            || self.ledger.pending_skills.is_some()
            || self.ledger.preparing.is_some()
            || self.ledger.active.iter().any(|id| id == tx)
            || self.ledger.retiring.contains(tx)
            || self
                .paths
                .runtime_destination(&journal_path(tx)?)?
                .try_exists()?
        {
            return Err(Error::InvalidState);
        }
        self.ledger.preparing = Some(tx.to_owned());
        self.save()
    }

    /// A failed CAS can have installed its output. A valid journal owns
    /// its backups even if record() reported failure. Only definite absence
    /// authorizes cleanup. Corrupt or unreadable journals keep the marker.
    pub fn recover_preparation(
        &mut self,
        mut remove_secrets: impl FnMut(&ProcessLock, &str) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let Some(tx) = self.ledger.preparing.as_deref() else {
            return Ok(());
        };
        let path = self.paths.runtime_destination(&journal_path(tx)?)?;
        if path.try_exists()? {
            let file = platform::open_target(&path, false)?;
            header::<Vec<IgnoredAny>>(&file, tx)?;
        } else {
            remove_secrets(&self.lock, tx)?;
        }
        self.ledger.preparing = None;
        self.save()
    }

    /// Write intent before replacing the target. The next lock holder can
    /// finish the ledger commit if the process died just after replacement.
    pub fn begin(
        &mut self,
        tx: &str,
        rollback: bool,
        patch: &FilePatch,
        mutable: &[&str],
    ) -> Result<(), Error> {
        self.begin_with_snapshot(tx, rollback, patch, mutable, None)
    }

    pub fn begin_with_snapshot(
        &mut self,
        tx: &str,
        rollback: bool,
        patch: &FilePatch,
        mutable: &[&str],
        snapshot: Option<AppliedSnapshot>,
    ) -> Result<(), Error> {
        if let Some(spec) = &snapshot {
            spec.validate(self.paths)?;
        }
        if self.ledger.pending.is_some() || self.ledger.pending_skills.is_some() {
            return Err(Error::InvalidState);
        }
        let mut after = patch.after.clone();
        if nonempty(&after) {
            if after.harness.is_some_and(|id| id != patch.harness) {
                return Err(Error::InvalidState);
            }
            after.harness = Some(patch.harness);
        }
        if self
            .ledger
            .preparing
            .as_deref()
            .is_some_and(|id| rollback || id != tx)
            || self.ledger.retiring.contains(tx)
        {
            return Err(Error::InvalidState);
        }
        let has_backups = self.ledger.preparing.take().is_some();
        self.ledger.pending = Some(Pending {
            has_backups,
            snapshot,
            tx_id: tx.to_owned(),
            rollback,
            path: patch.path.clone(),
            after,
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
            (false, true) if !first_claim => {
                // The transaction images already verify touched keys. Check
                // inherited keys too before binding an older ledger.
                if ownership.is_some_and(|o| o.harness.is_none() && nonempty(o))
                    && pending.after.keys.iter().any(|(key, owner)| {
                        !pending.expected.contains_key(key)
                            && !pending.require_absent.contains(key)
                            && entries
                                .get(key)
                                .is_none_or(|v| canonical_hash(v, mutable) != owner.sha256)
                    })
                {
                    return Err(Error::RecoveryRequired(pending.tx_id.clone()));
                }
                self.finish(true, persist)
            }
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
        // Confirmation changes the ledger only. Validate transaction identity
        // without admitting the journal's values for replay.
        self.pending_harness()?.ok_or(Error::UnknownTransaction)?;
        let pending = self
            .ledger
            .pending
            .as_ref()
            .filter(|pending| pending.tx_id == tx && pending.path == path)
            .ok_or(Error::UnknownTransaction)?;
        if applied && !pending.require_absent.is_empty() {
            validate(&pending.require_absent)?;
        }
        self.finish(applied, true)
    }

    pub fn finish(&mut self, applied: bool, persist: bool) -> Result<(), Error> {
        let pending = self.ledger.pending.take().ok_or(Error::InvalidState)?;
        if applied {
            if let Some(snapshot) = pending.snapshot {
                snapshot.validate(self.paths)?;
                self.preview_snapshot = Some(snapshot);
                self.ledger.snapshot_required = true;
            }
            self.ledger.targets.insert(pending.path, pending.after);
            if pending.rollback {
                self.ledger.active.retain(|id| *id != pending.tx_id);
            } else {
                self.ledger.active.push(pending.tx_id.clone());
            }
        }
        self.dirty = true;
        // Defer cleanup until preflight and ledger publication succeed.
        // An aborted takeover also needs retryable credential retirement.
        if !applied && !pending.rollback {
            if pending.has_backups {
                self.ledger.retiring.insert(pending.tx_id);
            } else {
                self.discard_on_save = Some(pending.tx_id);
            }
        }
        if persist {
            self.save()?;
        }
        Ok(())
    }

    /// Finish just the recovered MCP attempt. A failed cleanup leaves its
    /// durable marker for the next sync or explicit prune, without selecting
    /// any other transactions by age or count.
    pub fn retire_aborted(
        &mut self,
        tx: &str,
        remove_secrets: impl FnOnce(&ProcessLock, &str) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if !self.ledger.retiring.contains(tx) {
            return Ok(());
        }
        if self.dirty || self.ledger.pending.is_some() || self.ledger.pending_skills.is_some() {
            return Err(Error::InvalidState);
        }
        self.discard_attempt(tx, || remove_secrets(&self.lock, tx))?;
        self.ledger.retiring.remove(tx);
        self.save()
    }

    fn discard_attempt(
        &self,
        tx: &str,
        before_unlink: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        if self.ledger.active.iter().any(|id| id == tx) {
            return Err(Error::InvalidState);
        }
        let path = self.paths.runtime_destination(&journal_path(tx)?)?;
        if !path.try_exists()? {
            // A missing journal does not prove prefix cleanup succeeded.
            return before_unlink();
        }
        let dir = path.parent().ok_or(Error::InvalidDestination)?;
        let name = path.file_name().ok_or(Error::InvalidDestination)?;
        let parent = platform::Parent::pin(dir)?;
        let file = parent.target(name, false)?;
        let id = platform::file_identity(&file)?;
        if header::<[JournalTarget; 1]>(&file, tx)?.skills.is_some() {
            return Err(Error::InvalidState);
        }
        parent.verify(dir)?;
        if !parent.matches(name, id)? {
            return Err(Error::PathChanged);
        }
        before_unlink()?;
        parent.verify(dir)?;
        if !parent.remove(name, id)? {
            return Err(Error::PathChanged);
        }
        Ok(())
    }

    pub fn begin_skills(
        &mut self,
        journal: &Journal,
        rollback: bool,
        files: BTreeMap<PathBuf, [Option<String>; 2]>,
        rollback_undo: BTreeMap<HarnessId, crate::skills::ManifestUndo>,
        total: usize,
    ) -> Result<(), Error> {
        if self.ledger.pending.is_some()
            || self.ledger.pending_skills.is_some()
            || self.ledger.preparing.is_some()
            || self.ledger.retiring.contains(&journal.tx_id)
            || self.ledger.active.contains(&journal.tx_id) != rollback
        {
            return Err(Error::InvalidState);
        }
        let change = journal.skills.as_ref().ok_or(Error::InvalidState)?;
        let old = if rollback {
            &change.after
        } else {
            &change.before
        };
        if !journal.matches_skill_owner(&self.ledger.skills, rollback) {
            return Err(Error::StaleTransaction);
        }
        if self.ledger.skill_artifact.is_some() {
            return Err(Error::InvalidState);
        }
        let mut identities = BTreeMap::new();
        for (id, links) in &old.links {
            let root = old.roots.get(id).ok_or(Error::InvalidState)?;
            for (name, link) in links {
                crate::skills::validate_name(name)?;
                let path = root.join(name);
                let identity = crate::skills::artifact::identity(&path)?;
                link.verify(&path)?;
                identities.insert(path, identity);
            }
        }
        // Bind parents already owned by the starting state in the same
        // durable image as the initial cursor. Compensation must never
        // establish a fresh claim from a matching YAML fingerprint.
        for (name, policies) in &self.ledger.skills.policies {
            if policies[1].remove_agents() {
                crate::skills::validate_name(name)?;
                let parent = self
                    .paths
                    .config_dir()
                    .join("skills")
                    .join(name)
                    .join("agents");
                identities.insert(parent.clone(), crate::skills::artifact::identity(&parent)?);
            }
        }
        if !rollback_undo.is_empty() {
            if !rollback {
                return Err(Error::InvalidState);
            }
            // Rollback compensation must obey the same allocation ceiling.
            encode_bounded(&rollback_undo)?;
        }
        self.ledger.pending_skills = Some(crate::skills::Pending {
            rollback_undo,
            identities,
            tx_id: journal.tx_id.clone(),
            files,
            total,
            completed: 0,
            in_flight: None,
            rollback,
        });
        self.save()
    }

    pub fn checkpoint_skills(&mut self, index: usize, side: usize) -> Result<(), Error> {
        let pending = self
            .ledger
            .pending_skills
            .as_mut()
            .ok_or(Error::InvalidState)?;
        if side > 1 || pending.in_flight != Some(index) || index >= pending.total {
            return Err(Error::InvalidState);
        }
        pending.completed = index + side;
        pending.in_flight = None;
        self.save()?;
        #[cfg(feature = "cas-test-hooks")]
        crate::skills::interrupt()?;
        Ok(())
    }

    pub fn finish_skills(&mut self, tx: &str, applied: bool) -> Result<(), Error> {
        let pending = self
            .ledger
            .pending_skills
            .take()
            .filter(|p| p.tx_id == tx)
            .ok_or(Error::UnknownTransaction)?;
        let journal = self.journal(tx)?;
        if self.ledger.skill_artifact.is_some()
            || pending.in_flight.is_some()
            || pending.completed != if applied { pending.total } else { 0 }
            || pending.rollback != self.ledger.active.contains(&tx.to_owned())
            || !journal.matches_skill_owner(&self.ledger.skills, pending.rollback)
        {
            return Err(Error::InvalidState);
        }
        if applied {
            let change = journal.skills.ok_or(Error::InvalidState)?;
            if pending.rollback {
                self.ledger.active.retain(|id| id != tx);
                self.ledger.skills = change.before;
            } else {
                self.ledger.active.push(tx.to_owned());
                self.ledger.skills = if journal.detached_skills {
                    Default::default()
                } else {
                    change.after
                };
            }
        }
        self.save()
    }

    pub fn record(&self, journal: &Journal) -> Result<(), Error> {
        self.write_journal(&journal.tx_id, &encode_journal(journal)?)
    }

    pub fn record_prepared(&self, prepared: PreparedJournal) -> Result<Journal, Error> {
        self.write_journal(&prepared.journal.tx_id, &prepared.bytes)?;
        Ok(prepared.journal)
    }

    fn write_journal(&self, tx: &str, bytes: &[u8]) -> Result<(), Error> {
        let path = journal_path(tx)?;
        self.paths.create_backups()?;
        CasFileWriter::update_data(self.paths, &path, |old| {
            if old.is_some() {
                return Err(Error::ConcurrentWrite);
            }
            Ok(bytes.to_vec())
        })
    }

    pub fn journal(&self, tx: &str) -> Result<Journal, Error> {
        let path = self.paths.runtime_destination(&journal_path(tx)?)?;
        if !path.try_exists()? {
            return Err(Error::UnknownTransaction);
        }
        let file = platform::open_target(&path, false)?;
        let journal: Journal = read_journal(&file)?;
        if journal.tx_id != tx {
            return Err(Error::InvalidState);
        }
        journal.validate()?;
        Ok(journal)
    }

    /// Validate the target provenance before trying current replay rules.
    /// Legacy entries can be unsafe to replay even when their history is valid.
    pub fn rollback_candidate(&self, tx: &str) -> Result<Journal, Error> {
        self.history_metadata(tx)?;
        self.journal(tx)
    }

    fn history_metadata(&self, tx: &str) -> Result<Option<HistoryMetadata>, Error> {
        let other = history::<HistoryMetadata>(self.paths, tx)?;
        if let Some(file) = &other {
            super::validate_target(&file.path, file.harness, &file.before, &file.after)?;
        }
        if self.ledger.targets.iter().any(|(path, owner)| {
            owner.keys.values().any(|key| key.last_tx == tx)
                && other.as_ref().is_none_or(|file| {
                    path != &file.path || owner.harness.is_some_and(|id| id != file.harness)
                })
        }) {
            return Err(Error::InvalidState);
        }
        Ok(other)
    }

    pub fn check_skill_history(&self, tx: &str) -> Result<(), Error> {
        for newer in self.ledger.active.iter().rev() {
            if newer == tx {
                return Ok(());
            }
            if self.history_metadata(newer)?.is_none() {
                return Err(Error::StaleTransaction);
            }
        }
        Err(Error::UnknownTransaction)
    }

    /// A deletion has no live owner. Check later transactions for the same
    /// names, including case variants, without admitting them for replay.
    pub fn check_rollback_history(&self, tx: &str, patch: &FilePatch) -> Result<(), Error> {
        let position = self
            .ledger
            .active
            .iter()
            .position(|id| id == tx)
            .ok_or(Error::UnknownTransaction)?;
        let touched = patch.touched_names();
        for newer in &self.ledger.active[position + 1..] {
            let Some(other) = self.history_metadata(newer)? else {
                continue;
            };
            if other.path != patch.path {
                continue;
            }
            if other.harness != patch.harness {
                return Err(Error::InvalidState);
            }
            let names = super::touched_names(&other.edits, &other.before, &other.after);
            if !names.is_disjoint(&touched) {
                return Err(Error::StaleTransaction);
            }
        }
        Ok(())
    }

    pub fn resume_prune(&mut self) -> Result<(), Error> {
        if let Some(work) = &self.ledger.skill_artifact {
            let path = work.destination.clone();
            let backup_dir = self.paths.destination(Path::new("backups"))?;
            if self.ledger.pending_skills.is_some()
                || path.parent() != Some(backup_dir.as_path())
                || backup_dir != self.paths.data_dir().join("backups")
                || path.extension().is_none_or(|s| s != "copy")
            {
                return Err(Error::InvalidState);
            }
            crate::skills::artifact::resume(self, &path)?;
        }
        Ok(())
    }

    fn retention_directory(&self) -> Result<Option<(PathBuf, platform::Parent)>, Error> {
        let dir = self.paths.destination(Path::new("backups"))?;
        if dir != self.paths.data_dir().join("backups") {
            return Err(Error::InvalidDestination);
        }
        if !dir.try_exists()? {
            return Ok(None);
        }
        let parent = platform::Parent::pin(&dir)?;
        Ok(Some((dir, parent)))
    }

    /// Scan the same private files as prune, including inactive attempts.
    /// Pruning reopens and validates them again before considering deletion.
    pub fn check_retention_sizes(&self) -> Result<(), Error> {
        let Some((dir, parent)) = self.retention_directory()? else {
            return Ok(());
        };
        for name in parent.names()? {
            if retention_id(&name).is_some() {
                check_journal_size(&parent.target(&name, false)?)?;
            }
        }
        parent.verify(&dir)
    }

    /// The hook removes secret://backup/<tx>/... and must be idempotent.
    /// A failed hook leaves the journal available for a retry.
    pub fn prune(
        &mut self,
        retention: Retention,
        mut remove_secrets: impl FnMut(&ProcessLock, &str) -> Result<(), Error>,
    ) -> Result<usize, Error> {
        if self.ledger.pending.is_some() || self.ledger.pending_skills.is_some() {
            return Err(Error::InvalidState);
        }
        self.check_retention_sizes()?;
        self.recover_preparation(&mut remove_secrets)?;
        let Some((dir, parent)) = self.retention_directory()? else {
            if !self.ledger.retiring.is_empty() {
                // Recheck the ledger CAS even if an earlier retirement
                // attempt failed before saving this in-memory state.
                self.save()?;
                self.finish_retirements(remove_secrets)?;
            }
            return Ok(0);
        };
        self.resume_prune()?;
        let mut journals = Vec::new();
        for name in parent.names()? {
            let Some(tx) = retention_id(&name) else {
                continue;
            };
            let file = parent.target(&name, false)?;
            let id = platform::file_identity(&file)?;
            let info: JournalHeader<Vec<IgnoredAny>, Cleanup> = read_journal(&file)?;
            if info.tx_id != tx {
                return Err(Error::InvalidState);
            }
            let modified = file
                .metadata()?
                .modified()?
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            journals.push((
                info.created_at.min(modified),
                tx.to_owned(),
                name,
                id,
                info.skills,
            ));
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
        // Persist retirement and removal from the active set together,
        // before deleting any secrets. Always retry interrupted retirements,
        // including those that would now fall inside the retention window.
        let mut expired = Vec::new();
        for (index, (stamp, tx, name, id, skills)) in journals.into_iter().enumerate() {
            if index < retention.count
                && now.saturating_sub(stamp) <= retention.age.as_secs()
                && !self.ledger.retiring.contains(&tx)
            {
                continue;
            }
            parent.verify(&dir)?;
            if !parent.matches(&name, id)? {
                return Err(Error::PathChanged);
            }
            expired.push((tx, name, id, skills));
        }
        if expired.is_empty() && self.ledger.retiring.is_empty() {
            return Ok(0);
        }
        self.ledger
            .retiring
            .extend(expired.iter().map(|(tx, ..)| tx.clone()));
        self.ledger
            .active
            .retain(|tx| !self.ledger.retiring.contains(tx));
        self.save()?;

        let count = expired.len();
        for (tx, name, id, skills) in expired {
            parent.verify(&dir)?;
            if !parent.matches(&name, id)? {
                return Err(Error::PathChanged);
            }
            remove_secrets(&self.lock, &tx)?;
            if let Some(change) = skills {
                for (prefix, state) in [("", change.before), ("undo-", change.after)] {
                    for (id, links) in state.links {
                        for (name, link) in links {
                            if let crate::skills::linker::Tier::ManagedCopy { hash } = link.tier {
                                let path = crate::skills::backup(
                                    self.paths,
                                    &format!("{prefix}{tx}"),
                                    id,
                                    &name,
                                )?;
                                if path.try_exists()? {
                                    crate::skills::linker::remove_backup(self, &path, &hash)?
                                }
                            }
                        }
                    }
                }
            }
            parent.verify(&dir)?;
            if !parent.remove(&name, id)? {
                return Err(Error::PathChanged);
            }
            self.ledger.retiring.remove(&tx);
        }
        self.finish_retirements(remove_secrets)?;
        Ok(count)
    }

    fn finish_retirements(
        &mut self,
        mut remove_secrets: impl FnMut(&ProcessLock, &str) -> Result<(), Error>,
    ) -> Result<(), Error> {
        // A missing journal can mean either a completed unlink or independent
        // removal after cleanup failed. Retry every remaining prefix before
        // clearing any durable markers, including when the directory is gone.
        for tx in &self.ledger.retiring {
            remove_secrets(&self.lock, tx)?;
        }
        self.ledger.retiring.clear();
        self.save()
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
                alias_source: None,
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
        let mut hook = |_: &ProcessLock, id: &str| {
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

    #[test]
    fn r1_review_preparation_rechecks_journal_after_ambiguous_install() {
        let temp = crate::private_tempdir();
        let paths = HostPaths::resolve(&crate::HostEnv::isolated(temp.path())).unwrap();
        let journal = Journal::new(vec![]).unwrap();
        let mut store = Store::open(&paths).unwrap();
        store.prepare_backups(&journal.tx_id).unwrap();
        store.record(&journal).unwrap();
        drop(store);
        let path = paths.data_dir().join(journal_path(&journal.tx_id).unwrap());
        let valid = fs::read(&path).unwrap();
        fs::write(&path, b"{").unwrap();
        let mut reopened = Store::open(&paths).unwrap();
        assert!(matches!(
            reopened.prune(Retention::default(), |_, _| panic!("ambiguous journal")),
            Err(Error::InvalidState)
        ));
        drop(reopened);
        fs::write(&path, valid).unwrap();
        let mut reopened = Store::open(&paths).unwrap();
        assert_eq!(reopened.ledger.preparing.as_ref(), Some(&journal.tx_id));
        assert_eq!(
            reopened
                .prune(Retention::default(), |_, _| panic!("live journal"))
                .unwrap(),
            0
        );
        assert!(reopened.ledger.preparing.is_none());
        assert!(reopened.journal(&journal.tx_id).is_ok());
    }

    #[test]
    fn r1_review_preparation_retries_without_a_backups_directory() {
        let temp = crate::private_tempdir();
        let paths = HostPaths::resolve(&crate::HostEnv::isolated(temp.path())).unwrap();
        let mut store = Store::open(&paths).unwrap();
        store.prepare_backups("interrupted").unwrap();
        assert!(matches!(
            store.prune(Retention::default(), |_, _| Err(Error::InvalidSecretStore)),
            Err(Error::InvalidSecretStore)
        ));
        drop(store);
        let mut reopened = Store::open(&paths).unwrap();
        let mut removed = vec![];
        reopened
            .prune(Retention::default(), |_, tx| {
                removed.push(tx.to_owned());
                Ok(())
            })
            .unwrap();
        assert_eq!(removed, ["interrupted"]);
        drop(reopened);
        assert!(Store::open(&paths).unwrap().ledger.preparing.is_none());
    }

    fn expired_fixture(paths: &HostPaths) -> Store<'_> {
        let mut store = Store::open(paths).unwrap();
        let mut journal = Journal::new(vec![]).unwrap();
        journal.created_at = 1;
        journal.tx_id = "expired".into();
        store.record(&journal).unwrap();
        store.ledger.active.push(journal.tx_id);
        store.save().unwrap();
        store
    }

    #[test]
    fn r1_review_retirement_save_failure_preserves_backups() {
        let temp = crate::private_tempdir();
        let paths = HostPaths::resolve(&crate::HostEnv::isolated(temp.path())).unwrap();
        let mut store = expired_fixture(&paths);
        // Inject a ledger CAS conflict without invalidating the on-disk state.
        let state = paths.data_dir().join("state.json");
        let mut bytes = fs::read(&state).unwrap();
        bytes.push(b' ');
        fs::write(state, bytes).unwrap();
        let mut removed = false;
        let result = store.prune(Retention::default(), |_, _| {
            removed = true;
            Ok(())
        });
        assert!(matches!(result, Err(Error::ConcurrentWrite)));
        assert!(!removed, "cleanup ran before durable retirement");
        drop(store);
        let mut reopened = Store::open(&paths).unwrap();
        assert_eq!(reopened.ledger.active, ["expired"]);
        assert!(reopened.journal("expired").is_ok());
        assert_eq!(
            reopened.prune(Retention::default(), |_, _| Ok(())).unwrap(),
            1
        );
    }

    #[test]
    fn r1_review_cleanup_failure_leaves_retryable_retirement() {
        let temp = crate::private_tempdir();
        let paths = HostPaths::resolve(&crate::HostEnv::isolated(temp.path())).unwrap();
        let mut store = expired_fixture(&paths);
        let result = store.prune(Retention::default(), |_, _| Err(Error::InvalidSecretStore));
        assert!(matches!(result, Err(Error::InvalidSecretStore)));
        drop(store);
        let mut reopened = Store::open(&paths).unwrap();
        assert!(
            reopened.ledger.active.is_empty(),
            "failed cleanup left transaction active"
        );
        assert!(reopened.journal("expired").is_ok());
        let mut removed = Vec::new();
        let retention = Retention {
            count: 20,
            age: Duration::MAX,
        };
        assert_eq!(
            reopened
                .prune(retention, |_, tx| {
                    removed.push(tx.to_string());
                    Ok(())
                })
                .unwrap(),
            1
        );
        assert_eq!(removed, ["expired"]);
        assert!(matches!(
            reopened.journal("expired"),
            Err(Error::UnknownTransaction)
        ));
    }

    #[test]
    fn r2_retry_rechecks_cleanup_when_backups_directory_is_gone() {
        let temp = crate::private_tempdir();
        let paths = HostPaths::resolve(&crate::HostEnv::isolated(temp.path())).unwrap();
        let mut store = expired_fixture(&paths);
        let fail = |_: &ProcessLock, _: &str| Err(Error::InvalidSecretStore);
        assert!(store.prune(Retention::default(), fail).is_err());
        drop(store);
        fs::remove_file(paths.data_dir().join(journal_path("expired").unwrap())).unwrap();
        fs::remove_dir(paths.data_dir().join("backups")).unwrap();
        assert!(matches!(
            Store::open(&paths)
                .unwrap()
                .prune(Retention::default(), fail),
            Err(Error::InvalidSecretStore)
        ));
        let mut store = Store::open(&paths).unwrap();
        assert!(store.ledger.retiring.contains("expired"));
        let mut removed = vec![];
        store
            .prune(Retention::default(), |_, tx| {
                removed.push(tx.to_owned());
                Ok(())
            })
            .unwrap();
        assert_eq!(removed, ["expired"]);
        drop(store);
        assert!(Store::open(&paths).unwrap().ledger.retiring.is_empty());
    }
}
