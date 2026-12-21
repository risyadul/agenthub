//! The immutable journal describes both endpoints. The pending ledger records
//! a verified prefix plus at most one uncertain operation. Recovery can move
//! the boundary either way without treating partly projected YAML as input.
use super::*;
use hub_core::{
    fs::CasFileWriter,
    skills::{
        artifact, fingerprint,
        linker::{self, Link, Tier},
        policies::{self, Policy},
        tree_hash::tree_hash,
        Change, ManifestUndo,
    },
    state::{Journal, Store},
};
use std::collections::BTreeMap;

enum Step<'a> {
    Manifest(HarnessId, &'a Path, Render, Option<&'a ManifestUndo>),
    Policy(&'a str, usize, PathBuf),
    Link(HarnessId, &'a str, PathBuf),
}
type Images = BTreeMap<PathBuf, [Option<String>; 2]>;

fn link<'a>(state: &'a State, id: HarnessId, name: &str) -> Option<&'a Link> {
    state.links.get(&id)?.get(name)
}
fn policy(state: &State, name: &str, index: usize) -> Policy {
    state
        .policies
        .get(name)
        .map(|p| p[index].clone())
        .unwrap_or_default()
}
fn steps<'a>(
    paths: &HostPaths,
    before: &'a State,
    after: &'a State,
    journal: &'a Journal,
    compensation: Option<&'a BTreeMap<HarnessId, ManifestUndo>>,
) -> Result<Vec<Step<'a>>, Error> {
    validate(paths, before)?;
    validate(paths, after)?;
    let mut result = Vec::new();
    for (id, path, render) in manifests(before, after) {
        result.push(Step::Manifest(
            id,
            path,
            render,
            compensation
                .and_then(|map| map.get(&id))
                .or_else(|| journal.skills.as_ref()?.undo.get(&id)),
        ));
    }
    for name in before
        .policies
        .keys()
        .chain(after.policies.keys())
        .collect::<BTreeSet<_>>()
    {
        for (index, key) in ["SKILL.md", "agents/openai.yaml"].into_iter().enumerate() {
            if policy(before, name, index) != policy(after, name, index) {
                let path = paths.config_dir().join("skills").join(name).join(key);
                result.push(Step::Policy(name, index, path));
            }
        }
    }
    let mut names = BTreeSet::new();
    for state in [before, after] {
        for (&id, links) in &state.links {
            for name in links.keys() {
                skills::validate_name(name)?;
                names.insert((id, name));
            }
        }
    }
    for (id, name) in names {
        if link(before, id, name) != link(after, id, name) {
            let root = before
                .roots
                .get(&id)
                .or_else(|| after.roots.get(&id))
                .ok_or(Error::InvalidState)?;
            result.push(Step::Link(id, name, root.join(name)));
        }
    }
    for step in &result {
        skills::preflight_parent(step.path())?
    }
    Ok(result)
}
impl Step<'_> {
    fn check_binding(&self, store: &Store, states: [&State; 2]) -> Result<(), Error> {
        // Either endpoint can own the generated directory. Compensation
        // reverses the same step, including its ownership requirements.
        let generated = match self {
            Self::Link(_, _, path) => return artifact::check_claim(store, path),
            Self::Policy(name, 1, _) => states.iter().any(|state| {
                state
                    .policies
                    .get(*name)
                    .is_some_and(|pair| pair[1].remove_agents())
            }),
            _ => false,
        };
        check_parent(
            store,
            self.path().parent().ok_or(Error::InvalidSkill)?,
            generated,
        )
    }

    fn path(&self) -> &Path {
        match self {
            Self::Manifest(_, p, _, _) => p,
            Self::Policy(_, _, p) | Self::Link(_, _, p) => p,
        }
    }
    fn render(
        &self,
        paths: &HostPaths,
        old: &State,
        new: &State,
        raw: Option<&[u8]>,
    ) -> Result<Option<Vec<u8>>, Error> {
        match self {
            Self::Manifest(id, path, render, undo) => {
                if config_path(paths, *id)? != *path {
                    return Err(Error::PathChanged);
                }
                let mut projected = new.clone();
                let result = render(raw, old, &mut projected)?;
                if projected != *new {
                    return Err(Error::SkillConflict);
                }
                if let Some(layout) = undo.filter(|u| u.after == fingerprint(raw)) {
                    // The semantic renderer above still validates ownership.
                    // Use offsets only against the exact recorded image.
                    let original = restore_manifest(*id, raw, layout)?;
                    let mut check = old.clone();
                    if render(original.as_deref(), new, &mut check)?.as_deref() != raw
                        || check != *old
                    {
                        return Err(Error::SkillConflict);
                    }
                    return Ok(original);
                }
                Ok(result)
            }
            Self::Policy(name, index, path) => {
                direct(path)?;
                let prior = policy(old, name, *index);
                let expected = policy(new, name, *index);
                let fields = expected.fields.keys().copied().collect::<Vec<_>>();
                let text = raw
                    .map(std::str::from_utf8)
                    .transpose()
                    .map_err(|_| Error::InvalidSkill)?;
                let agents = path.parent().ok_or(Error::InvalidState)?.try_exists()?
                    && !expected.remove_agents();
                let (result, actual) =
                    policies::render(text, &prior, &fields, *index == 1, agents)?;
                if actual != expected {
                    return Err(Error::SkillConflict);
                }
                Ok(result.map(String::into_bytes))
            }
            _ => Err(Error::InvalidState),
        }
    }
    fn verify(&self, state: &State, files: &Images, side: usize) -> Result<(), Error> {
        if let Self::Link(id, name, path) = self {
            return match link(state, *id, name) {
                Some(l) => l.verify(path),
                None => linker::absent(path),
            };
        }
        let raw = read(self.path())?;
        if fingerprint(raw.as_deref()) != files.get(self.path()).ok_or(Error::InvalidState)?[side] {
            return Err(Error::ConcurrentWrite);
        }
        Ok(())
    }
    fn write_file(
        &self,
        store: &mut Store,
        paths: &HostPaths,
        from: &State,
        to: &State,
        images: &Images,
        side: usize,
    ) -> Result<(), Error> {
        let path = self.path();
        let pair = images.get(path).ok_or(Error::InvalidState)?;
        let parent = path.parent().ok_or(Error::InvalidSkill)?;
        self.check_binding(store, [from, to])?;
        let patch = |raw: Option<&[u8]>| {
            if fingerprint(raw) != pair[1 - side] {
                return Err(Error::ConcurrentWrite);
            }
            let bytes = self.render(paths, from, to, raw)?;
            if fingerprint(bytes.as_deref()) != pair[side] {
                return Err(Error::ConcurrentWrite);
            }
            Ok(bytes)
        };
        let raw = read(path)?;
        let output = patch(raw.as_deref())?;
        if raw == output {
            return Ok(());
        }
        if output.is_none() {
            self.check_binding(store, [from, to])?;
            skills::remove_generated(store, path, &raw.ok_or(Error::ConcurrentWrite)?)?;
        } else {
            if matches!(self, Self::Manifest(..)) {
                paths.create_harness_parent(path)?
            } else if !parent.try_exists()? {
                skills::make_dir(parent)?;
                remember_parent(store, parent)?;
                store.save()?;
            }
            CasFileWriter::default().update(path, |raw| {
                self.check_binding(store, [from, to])?;
                patch(raw)?.ok_or(Error::ConcurrentWrite)
            })?;
        }
        Ok(())
    }
}

fn check_parent(store: &Store, path: &Path, generated: bool) -> Result<(), Error> {
    let pending = store
        .ledger
        .pending_skills
        .as_ref()
        .ok_or(Error::InvalidState)?;
    if let Some(expected) = pending.identities.get(path) {
        // While an owned directory is isolated its public name is absent.
        // Artifact recovery independently checks the isolated identity.
        if store
            .ledger
            .skill_artifact
            .as_ref()
            .is_some_and(|a| a.destination == path)
            && !path.try_exists()?
        {
            return Ok(());
        }
        if artifact::identity(path)? != *expected {
            return Err(Error::PathChanged);
        }
    } else if generated {
        // Only absence permits an unclaimed parent. A matching YAML file
        // cannot substitute for the durable identity saved after mkdir.
        artifact::check_claim(store, path)?;
    }
    Ok(())
}

// Called only after exclusive directory creation.
fn remember_parent(store: &mut Store, path: &Path) -> Result<(), Error> {
    let identities = &mut store
        .ledger
        .pending_skills
        .as_mut()
        .ok_or(Error::InvalidState)?
        .identities;
    if identities.contains_key(path) {
        return Err(Error::PathChanged);
    }
    identities.insert(path.into(), artifact::identity(path)?);
    Ok(())
}

struct Run<'a> {
    paths: &'a HostPaths,
    tx: &'a str,
    states: [&'a State; 2],
    rollback: bool,
    files: Images,
}

impl Run<'_> {
    fn change_link(
        &self,
        store: &mut Store,
        id: HarnessId,
        name: &str,
        path: &Path,
        side: usize,
        uncertain: bool,
    ) -> Result<(), Error> {
        let old = link(self.states[1 - side], id, name);
        let new = link(self.states[side], id, name);
        // Both halves of a replacement are replayable. Keep a separate
        // backup for an interrupted inverse so it too can be compensated.
        let backup = |reverse: bool| {
            let tx = if reverse {
                format!("undo-{}", self.tx)
            } else {
                self.tx.to_owned()
            };
            skills::backup(self.paths, &tx, id, name)
        };
        let reverse = self.rollback ^ (side == 0);
        if let Some(prev) = old {
            if !uncertain || linker::absent(path).is_err() {
                prev.verify(path)?;
                if let Tier::ManagedCopy { hash } = &prev.tier {
                    let saved = backup(reverse)?;
                    if !saved.try_exists()? {
                        linker::copy_tracked(Some(store), path, &saved, hash)?
                    }
                    if tree_hash(&saved)? != *hash {
                        return Err(Error::SkillConflict);
                    }
                }
                // A replacement must still be authorized while the original
                // is intact, including after a potentially slow copy backup.
                if let Some(next) = new {
                    ApprovedSources::check_replacement(self.paths, name, &next.source)?;
                }
                prev.remove_tracked(Some(store), path)?;
            }
        }
        if let Some(next) = new {
            ApprovedSources::check_replacement(self.paths, name, &next.source)?;
            self.paths.create_harness_parent(path)?;
            if let Tier::ManagedCopy { hash } = &next.tier {
                let saved = backup(!reverse)?;
                if saved.try_exists()? {
                    return linker::copy_tracked(Some(store), &saved, path, hash);
                }
                // Compensation must use the complete original, even when
                // the current source has the same normalized digest.
                if reverse || side == 0 {
                    return Err(Error::SkillConflict);
                }
            }
            next.install_tracked(Some(store), path)?;
        }
        Ok(())
    }
    fn execute(
        &self,
        store: &mut Store<'_>,
        steps: &[Step<'_>],
        applied: bool,
    ) -> Result<(), Error> {
        let side = usize::from(applied);
        let [from, to] = [self.states[1 - side], self.states[side]];
        let pending = store
            .ledger
            .pending_skills
            .as_ref()
            .ok_or(Error::InvalidState)?;
        if pending.total != steps.len()
            || pending.completed > steps.len()
            || pending.in_flight.is_some_and(|i| {
                i >= steps.len() || !(i == pending.completed || i + 1 == pending.completed)
            })
        {
            return Err(Error::InvalidState);
        }
        let done = pending.completed;
        let inflight = pending.in_flight;
        // Never infer a first claim from a matching target or digest.
        // The only admissible public identity was pinned before removal or
        // durably recorded at the private staging name before publication.
        for step in steps {
            step.check_binding(store, self.states)?;
        }
        if let Some(work) = &store.ledger.skill_artifact {
            let step = steps
                .get(inflight.ok_or(Error::InvalidState)?)
                .ok_or(Error::InvalidState)?;
            let path = work.destination.clone();
            let allowed = match step {
                Step::Link(id, name, _) => {
                    path == skills::backup(self.paths, self.tx, *id, name)?
                        || path
                            == skills::backup(self.paths, &format!("undo-{}", self.tx), *id, name)?
                }
                Step::Policy(_, 1, file) => file.parent() == Some(path.as_path()),
                _ => false,
            };
            if path != step.path() && !allowed {
                return Err(Error::InvalidState);
            }
            artifact::resume(store, &path)?;
        }
        // Refuse unrelated edits before attempting even the first repair.
        for (i, step) in steps.iter().enumerate() {
            if Some(i) != inflight {
                let current = usize::from(i < done);
                step.verify(self.states[current], &self.files, current)?;
            }
        }
        // A discovery root may have gained an unmanaged skill since the
        // original preview. Allow only links verified at the current cursor.
        let mut current = self.states[0].clone();
        for (i, step) in steps.iter().enumerate() {
            if let Step::Link(id, name, path) = step {
                let links = current.links.entry(*id).or_default();
                if Some(i) == inflight && linker::absent(path).is_ok() {
                    links.remove(*name);
                    continue;
                }
                if i < done
                    || Some(i) == inflight && step.verify(self.states[1], &self.files, 1).is_ok()
                {
                    match link(self.states[1], *id, name) {
                        Some(item) => {
                            links.insert((*name).to_owned(), item.clone());
                        }
                        None => {
                            links.remove(*name);
                        }
                    }
                }
            }
        }
        check_exclusions(self.paths, &current, to, false)?;
        let mut order: Vec<_> = if applied {
            (done..steps.len()).collect()
        } else {
            (0..done).rev().collect()
        };
        if let Some(index) = inflight {
            if order.first() != Some(&index) {
                order.insert(0, index)
            }
        }
        for i in order {
            let step = &steps[i];
            let uncertain = Some(i) == inflight;
            if !uncertain {
                step.verify(from, &self.files, 1 - side)?;
                store
                    .ledger
                    .pending_skills
                    .as_mut()
                    .ok_or(Error::InvalidState)?
                    .in_flight = Some(i);
                store.save()?;
            }
            step.check_binding(store, self.states)?;
            if !uncertain || step.verify(to, &self.files, side).is_err() {
                match step {
                    Step::Link(id, name, path) => {
                        self.change_link(store, *id, name, path, side, uncertain)?
                    }
                    _ => step.write_file(store, self.paths, from, to, &self.files, side)?,
                }
            }
            step.verify(to, &self.files, side)?;
            // File isolation may have finished on restart. Complete the
            // directory half independently before publishing a copy.
            if let Step::Policy(name, 1, path) = step {
                if policy(from, name, 1).remove_agents() && self.files[path][side].is_none() {
                    let parent = path.parent().ok_or(Error::InvalidSkill)?;
                    if parent.try_exists()? {
                        skills::remove_empty(store, parent)?;
                    }
                }
            }
            step.check_binding(store, self.states)?;
            store.checkpoint_skills(i, side)?;
        }
        for step in steps {
            step.check_binding(store, self.states)?;
            step.verify(to, &self.files, side)?
        }
        for (id, links) in &to.links {
            let dir = to.roots.get(id).ok_or(Error::InvalidState)?;
            for (name, l) in links {
                l.verify(&dir.join(name))?;
                artifact::check_claim(store, &dir.join(name))?
            }
        }
        for (name, policies) in &to.policies {
            for (index, key) in ["SKILL.md", "agents/openai.yaml"].into_iter().enumerate() {
                if !policies[index].fields.is_empty() {
                    let path = self.paths.config_dir().join("skills").join(name).join(key);
                    let bytes = read(&path)?;
                    Step::Policy(name, index, path).render(self.paths, to, to, bytes.as_deref())?;
                }
            }
        }
        check_exclusions(self.paths, to, to, false)?;
        store.finish_skills(self.tx, applied)
    }
}

fn restore_manifest(
    id: HarnessId,
    raw: Option<&[u8]>,
    layout: &ManifestUndo,
) -> Result<Option<Vec<u8>>, Error> {
    let empty: &[u8] = if id == Antigravity { b"{}" } else { b"" };
    let mut bytes = raw.unwrap_or(empty).to_vec();
    // Both renderers remove spans first and then add generated syntax.
    // Undo in reverse edit order so each offset addresses its own image.
    for &(offset, len) in layout.deletions.iter().rev() {
        let end = offset
            .checked_add(len)
            .filter(|end| *end <= bytes.len())
            .ok_or(Error::SkillConflict)?;
        bytes.drain(offset..end);
    }
    for (offset, part) in layout.insertions.iter().rev() {
        if *offset > bytes.len() {
            return Err(Error::SkillConflict);
        }
        bytes.splice(*offset..*offset, part.bytes());
    }
    let restored = if layout.before.is_none() && bytes == empty {
        None
    } else {
        Some(bytes)
    };
    if fingerprint(restored.as_deref()) != layout.before {
        return Err(Error::SkillConflict);
    }
    Ok(restored)
}

// Capture only the owned syntax and offsets from the exact input to this
// operation. A rollback may be editing a newer document than the sync did.
fn capture_manifest(
    id: HarnessId,
    raw: Option<&[u8]>,
    before: &State,
    projected: &mut State,
) -> Result<(Option<Vec<u8>>, ManifestUndo), Error> {
    let render = match id {
        Codex => codex::disables_with_undo,
        Antigravity => antigravity::exclusions_with_undo,
        _ => return Err(Error::InvalidState),
    };
    let mut layout = ManifestUndo::default();
    let result = render(raw, before, projected, &mut layout)?;
    layout.before = fingerprint(raw);
    layout.after = fingerprint(result.as_deref());
    if restore_manifest(id, result.as_deref(), &layout)?.as_deref() != raw {
        return Err(Error::SkillConflict);
    }
    Ok((result, layout))
}

/// Capture the removal-time positions, which can differ from the original
/// installation if a user has since inserted comments or spaced the array.
pub fn change(before: State, mut after: State, codex: Option<&[u8]>) -> Result<Change, Error> {
    if codex.is_some() && after.codex_config.is_some() {
        after.created_codex_file = before.created_codex_file;
        after.codex_separator = before.codex_separator;
    }
    let mut undo = BTreeMap::new();
    for (id, path, _) in manifests(&before, &after.clone()) {
        let raw = match (id, codex) {
            (Codex, Some(projected)) => Some(projected.to_vec()),
            _ => read(path)?,
        };
        let mut projected = after.clone();
        let (output, layout) = capture_manifest(id, raw.as_deref(), &before, &mut projected)?;
        if id == Codex && codex.is_some() {
            after.codex_separator = projected.codex_separator;
        }
        if projected != after {
            return Err(Error::ConcurrentWrite);
        }
        if output != raw {
            undo.insert(id, layout);
        }
    }
    Ok(Change {
        before,
        after,
        undo,
    })
}

fn endpoints(journal: &Journal, rollback: bool) -> Result<[&State; 2], Error> {
    let change = journal.skills.as_ref().ok_or(Error::InvalidState)?;
    Ok(if rollback {
        [&change.after, &change.before]
    } else {
        [&change.before, &change.after]
    })
}

pub fn commit(
    paths: &HostPaths,
    store: &mut Store<'_>,
    journal: &Journal,
    rollback: bool,
) -> Result<(), Error> {
    guard_mounts(paths)?;
    let [old, next] = endpoints(journal, rollback)?;
    let actions = steps(paths, old, next, journal, None)?;
    check_exclusions(paths, old, next, rollback)?;
    let mut files = Images::new();
    let mut rollback_undo = BTreeMap::new();
    for action in &actions {
        if matches!(action, Step::Link(..)) {
            continue;
        }
        let raw = read(action.path())?;
        let expected = action.render(paths, old, next, raw.as_deref())?;
        if let Step::Manifest(id, path, render, journal_undo) = action {
            if rollback && expected != raw {
                let mut projected = next.clone();
                let (semantic, layout) =
                    capture_manifest(*id, raw.as_deref(), old, &mut projected)?;
                if projected != *next {
                    return Err(Error::SkillConflict);
                }
                if semantic == expected {
                    rollback_undo.insert(*id, layout);
                }
            }
            // A byte-exact journal inverse can differ from the semantic
            // edit. In that case its validated original forward transform
            // must reproduce the live input without any extra layout.
            let inverse =
                Step::Manifest(*id, path, *render, rollback_undo.get(id).or(*journal_undo));
            if inverse.render(paths, next, old, expected.as_deref())? != raw {
                return Err(Error::SkillConflict);
            }
        }
        files.insert(
            action.path().to_owned(),
            [
                fingerprint(raw.as_deref()),
                fingerprint(expected.as_deref()),
            ],
        );
    }
    store.begin_skills(
        journal,
        rollback,
        files.clone(),
        rollback_undo,
        actions.len(),
    )?;
    Run {
        paths,
        tx: &journal.tx_id,
        states: [old, next],
        rollback,
        files,
    }
    .execute(store, &actions, true)
}

pub fn recover(
    paths: &HostPaths,
    store: &mut Store<'_>,
    tx: &str,
    applied: bool,
) -> Result<(), Error> {
    guard_mounts(paths)?;
    let pending = store
        .ledger
        .pending_skills
        .as_ref()
        .filter(|p| p.tx_id == tx)
        .ok_or(Error::UnknownTransaction)?;
    let journal = store.journal(tx)?;
    let states = endpoints(&journal, pending.rollback)?;
    if !journal.matches_skill_owner(&store.ledger.skills, pending.rollback)
        || pending.rollback != store.ledger.active.contains(&pending.tx_id)
    {
        return Err(Error::InvalidState);
    }
    let compensation = (pending.rollback && !applied).then(|| pending.rollback_undo.clone());
    let actions = steps(paths, states[0], states[1], &journal, compensation.as_ref())?;
    Run {
        paths,
        tx,
        states,
        rollback: pending.rollback,
        files: pending.files.clone(),
    }
    .execute(store, &actions, applied)
}
