//! The original directories stay in place. Register verified copies using
//! the normal managed-copy tier, with a single new canonical source.
use super::{names, Review};
use crate::{
    config::Config,
    fs::CasFileWriter,
    planner::skills::{inventory, mounts},
    redact,
    skills::{
        self,
        linker::{self, Link, Tier},
        pinned::{Dir, Kind},
        tree_hash, State,
    },
    state::{HarnessId, Store},
    Error, HostPaths,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use toml_edit::{value, Array, Item, Table};

struct Candidate {
    root: PathBuf,
    source: PathBuf,
    target: Option<HarnessId>,
    label: &'static str,
    external: bool,
}
#[derive(serde::Serialize)]
pub struct Group {
    pub name: String,
    pub copies: Vec<&'static str>,
    pub diffs: Vec<String>,
    pub external: bool,
}

#[derive(Default)]
pub struct Skills {
    pub groups: Vec<Group>,
    pub review: Review,
    broken: BTreeMap<(&'static str, String), (crate::skills::pinned::Entry, PathBuf)>,
    copies: Vec<(PathBuf, PathBuf, String)>,
    claims: State,
    pub dangling: BTreeSet<(&'static str, String)>,
    pub notices: Vec<String>,
}

type Root = (&'static str, Option<HarnessId>, PathBuf);
fn roots(paths: &HostPaths) -> Result<Vec<Root>, Error> {
    use HarnessId::*;
    let mut roots = vec![];
    for (label, id, dir) in [
        ("claude", Some(Claude), ".claude/skills"),
        ("agents", Some(Codex), ".agents/skills"),
        ("antigravity", Some(Antigravity), ".gemini/config/skills"),
        ("gemini-cli", None, ".gemini/skills"),
    ] {
        roots.push((label, id, skills::harness_path(paths, dir)?))
    }
    let home = paths.codex_home()?;
    let codex = if let Ok(rel) = home.strip_prefix(paths.home()?) {
        fs::canonicalize(paths.home()?)?.join(rel)
    } else {
        home.to_owned()
    }
    .join("skills");
    skills::direct(&codex)?;
    if !roots.iter().any(|(_, _, r)| r == &codex) {
        roots.push(("codex", None, paths.harness_destination(&codex)?));
    }
    Ok(roots)
}

impl Skills {
    pub fn plan(
        paths: &HostPaths,
        hub: &mut Config,
        enabled: &BTreeSet<HarnessId>,
    ) -> Result<Self, Error> {
        Self::choose(paths, hub, enabled, &Default::default(), None)
    }

    pub fn choose(
        paths: &HostPaths,
        hub: &mut Config,
        enabled: &BTreeSet<HarnessId>,
        choices: &BTreeMap<String, String>,
        selected: Option<&BTreeSet<String>>,
    ) -> Result<Self, Error> {
        let mut remaining = choices.clone();
        let mut plan = Self::default();
        let mut groups: BTreeMap<String, Vec<Candidate>> = BTreeMap::new();
        let roots = roots(paths)?;
        let existing_mounts = mounts(paths, hub)?;
        let existing: BTreeSet<_> = inventory(paths, hub, enabled)?
            .into_keys()
            .map(|key| key.to_ascii_lowercase())
            .collect();
        let mut blocked = BTreeSet::new();
        for (label, target, root) in &roots {
            skills::disjoint(root, paths.data_dir())?;
            skills::disjoint(root, paths.config_dir())?;
            if !root.try_exists()? {
                continue;
            }
            let dir = Dir::new(root)?;
            let mut leaves = dir.names()?;
            leaves.sort();
            for leaf in leaves {
                // Reserve the name before any skip. A successful candidate
                // can release only its own reservation, never an earlier
                // root's conflict (including a different case spelling).
                let folded = leaf.to_ascii_lowercase();
                let reserved = blocked.insert(folded.clone());
                let Some(name) = leaf.to_str() else { continue };
                if [".system", "synced"]
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(name))
                {
                    plan.notices.push(format!(
                        "{label} {} AppManaged. Skipped.",
                        redact::text(name)
                    ));
                    continue;
                }
                if skills::validate_name(name).is_err() || redact::text(name) != name {
                    continue;
                }
                if *label == "codex" {
                    plan.notices.push(format!("codex {name} is unmanaged. Manually migrate from CODEX_HOME/skills to .agents/skills before adopting."));
                    continue;
                }
                let entry = dir.entry(&leaf)?;
                let path = root.join(name);
                let external = entry.kind == Kind::Link;
                let source = match entry.kind {
                    Kind::File => continue,
                    Kind::Directory => path,
                    Kind::Link => {
                        let dest = dir.read_link(&leaf)?;
                        dir.check(&leaf, entry)?;
                        let relative = !dest.is_absolute();
                        let dest = root.join(dest);
                        if dest
                            .components()
                            .any(|p| matches!(p, std::path::Component::ParentDir))
                            || skills::direct(&dest).is_err()
                        {
                            plan.notices
                                .push(format!("{label} {name} unsafe link skipped"));
                            continue;
                        }
                        if !dest.try_exists()? {
                            plan.review.observe(
                                &serde_json::to_vec(&entry).map_err(|_| Error::InvalidSkill)?,
                            );
                            plan.review.observe(dest.as_os_str().as_encoded_bytes());
                            plan.broken.insert((label, name.to_owned()), (entry, dest));
                            plan.dangling.insert((label, name.to_owned()));
                            plan.notices.push(format!("{label} {name} dangling link queued for cleanup. Review before removal."));
                            continue;
                        }
                        if relative
                            || dest.to_str().is_none()
                            || dest.file_name() != Some(leaf.as_os_str())
                            || !dest.is_dir()
                            || roots.iter().any(|(_, _, r)| dest.starts_with(r))
                            || dest.starts_with(paths.config_dir())
                        {
                            plan.notices
                                .push(format!("{label} {name} non-mount link skipped"));
                            continue;
                        }
                        let mount = dest.parent().ok_or(Error::InvalidSkill)?;
                        skills::disjoint(mount, paths.config_dir())?;
                        skills::disjoint(mount, paths.data_dir())?;
                        for (_, _, other) in &roots {
                            skills::disjoint(mount, other)?;
                        }
                        dest
                    }
                };
                let md = source.join("SKILL.md");
                skills::direct(&md)?;
                if !md.is_file() {
                    continue;
                }
                dir.check(&leaf, entry)?;
                if reserved {
                    blocked.remove(&folded);
                }
                groups.entry(name.into()).or_default().push(Candidate {
                    label,
                    root: root.clone(),
                    source,
                    target: *target,
                    external,
                });
            }
            dir.verify()?;
        }
        let mut additions: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for (name, candidates) in groups {
            let folded = name.to_ascii_lowercase();
            if blocked.contains(std::ffi::OsStr::new(&folded)) {
                plan.notices.push(format!("{name} has a conflicting entry in another skill root. Left unmanaged for manual resolution."));
                continue;
            }
            let targets: BTreeSet<_> = candidates
                .iter()
                .filter_map(|c| c.target)
                .filter(|id| enabled.contains(id))
                .collect();
            if targets.is_empty() {
                plan.notices.push(format!(
                    "{name} has no enabled skill target. Left unmanaged."
                ));
                continue;
            }
            if !seen.insert(folded.clone()) {
                return Err(Error::SkillConflict);
            }
            let local = paths.config_dir().join("skills").join(&name);
            skills::direct(&local)?;
            if local.try_exists()? || existing.contains(&folded) {
                plan.notices.push(format!(
                    "{name} already present in the hub. Copies unchanged."
                ));
                continue;
            }
            let first = &candidates[0];
            let tree = tree_hash::import_tree(&first.source)?;
            let mut group = Group {
                name: name.clone(),
                copies: candidates.iter().map(|c| c.label).collect(),
                diffs: vec![],
                external: candidates.iter().any(|c| c.external),
            };
            let mut hashes = BTreeMap::from([(first.label, tree_hash::digest(&tree))]);
            for other in &candidates[1..] {
                let next = tree_hash::import_tree(&other.source)?;
                hashes.insert(other.label, tree_hash::digest(&next));
                if tree != next
                    || (first.external || other.external) && first.source != other.source
                {
                    let diff = drift_diff(&mut plan.notices, &name, first, other, &tree, &next)?;
                    group
                        .diffs
                        .push(format!("{} / {} {diff}", first.label, other.label));
                }
            }
            for c in &candidates {
                plan.review.observe(c.label.as_bytes());
                plan.review.observe(c.source.as_os_str().as_encoded_bytes());
                plan.review.observe(hashes[c.label].as_bytes());
            }
            let drift = !group.diffs.is_empty();
            let external = group.external;
            plan.groups.push(group);
            if selected.is_some_and(|names| !names.contains(&name)) {
                continue;
            }
            if drift && selected.is_some() && !remaining.contains_key(&name) {
                return Err(Error::SkillConflict);
            }
            let first = if drift {
                let Some(choice) = remaining.remove(&name) else {
                    continue;
                };
                // A different symlink cannot be claimed as pointing at this
                // source. Leave conflicting mounts for manual resolution.
                if external {
                    return Err(Error::SkillConflict);
                }
                candidates
                    .iter()
                    .find(|c| c.label == choice)
                    .ok_or(Error::InvalidSkill)?
            } else {
                first
            };
            let hash = &hashes[first.label];
            let source = if first.external {
                let parent = first.source.parent().ok_or(Error::InvalidSkill)?;
                additions
                    .entry(parent.to_owned())
                    .or_default()
                    .push(name.clone());
                plan.notices
                    .push(format!("{name} register read-only external mount"));
                first.source.clone()
            } else {
                linker::absent(&local)?;
                plan.copies
                    .push((first.source.clone(), local.clone(), hash.clone()));
                plan.notices
                    .push(format!("{name} merge {} skill copies", candidates.len()));
                local
            };
            for c in candidates {
                let Some(id) = c.target.filter(|h| enabled.contains(h)) else {
                    continue;
                };
                let path = c.root.join(&name);
                let tier = if c.external {
                    linker::live_tier(&path)?
                } else {
                    // Keep the original intact until the next reviewed sync.
                    Tier::ManagedCopy {
                        hash: hashes[c.label].clone(),
                    }
                };
                let link = Link {
                    source: source.clone(),
                    tier,
                };
                link.verify(&path)?;
                plan.claims.roots.insert(id, c.root);
                plan.claims
                    .links
                    .entry(id)
                    .or_default()
                    .insert(name.clone(), link);
            }
            let settings = hub.document().get("skills");
            if settings
                .is_some_and(|s| !s.is_table() || s.get("overrides").is_some_and(|o| !o.is_table()))
            {
                return Err(Error::InvalidSkill);
            }
            if settings.is_none_or(|s| {
                s.get(&name).is_none() && s.get("overrides").and_then(|o| o.get(&name)).is_none()
            }) {
                hub.edit(|doc| {
                    let settings = doc
                        .entry("skills")
                        .or_insert(Item::Table(Table::new()))
                        .as_table_mut()
                        .unwrap();
                    let overrides = settings
                        .entry("overrides")
                        .or_insert(Item::Table(Table::new()));
                    let mut skill = Table::new();
                    skill["harnesses"] = names(targets);
                    overrides[&name] = Item::Table(skill);
                })?;
            }
        }
        if !additions.is_empty() {
            register_mounts(hub, &existing_mounts, additions)?;
        }
        if selected.is_some_and(|names| {
            !names
                .iter()
                .all(|n| plan.groups.iter().any(|g| g.name == *n))
        }) {
            return Err(Error::SkillConflict);
        }
        if !remaining.is_empty() {
            return Err(Error::InvalidSkill);
        }
        Ok(plan)
    }

    /// Only remove explicitly selected links from the current scan. Recheck
    /// the pinned entry and its destination immediately before unlinking.
    pub fn cleanup(
        &mut self,
        paths: &HostPaths,
        selected: &[(String, String)],
    ) -> Result<(), Error> {
        let roots = roots(paths)?;
        let mut pending = vec![];
        for (label, name) in selected {
            let &(id, _, ref root) = roots
                .iter()
                .find(|(id, _, _)| id == label)
                .ok_or(Error::InvalidSkill)?;
            if !self.dangling.remove(&(id, name.clone())) {
                return Err(Error::SkillConflict);
            }
            let parent = Dir::new(root)?;
            let leaf = name.as_ref();
            let entry = parent.entry(leaf)?;
            if entry.kind != Kind::Link {
                return Err(Error::SkillConflict);
            }
            let dest = root.join(parent.read_link(leaf)?);
            if self.broken.get(&(id, name.clone())) != Some(&(entry, dest.clone())) {
                return Err(Error::SkillConflict);
            }
            skills::direct(&dest)?;
            if dest.try_exists()? {
                return Err(Error::SkillConflict);
            }
            pending.push((parent, leaf, entry, dest));
        }
        for (parent, leaf, entry, dest) in pending {
            skills::direct(&dest)?;
            if dest.try_exists()? {
                return Err(Error::SkillConflict);
            }
            parent.unlink(leaf, entry)?;
        }
        Ok(())
    }

    pub fn apply(&self, paths: &HostPaths, store: &mut Store) -> Result<(), Error> {
        let root = paths.config_dir().join("skills");
        if !self.copies.is_empty() {
            skills::direct(&root)?;
            if !root.try_exists()? {
                skills::make_dir(&root)?;
            }
        }
        for (src, dst, hash) in &self.copies {
            linker::copy(src, dst, hash)?;
        }
        for (&id, links) in &self.claims.links {
            let root = &self.claims.roots[&id];
            let state = &mut store.ledger.skills;
            if state
                .roots
                .insert(id, root.clone())
                .is_some_and(|p| p != *root)
            {
                return Err(Error::PathChanged);
            }
            for (name, link) in links {
                link.verify(&root.join(name))?;
                if state
                    .links
                    .entry(id)
                    .or_default()
                    .insert(name.clone(), link.clone())
                    .is_some()
                {
                    return Err(Error::SkillConflict);
                }
            }
        }
        if !self.claims.links.is_empty() {
            store.save()?;
        }
        if !self.dangling.is_empty()
            || paths
                .destination(Path::new("dangling-skills.json"))?
                .try_exists()?
        {
            let queue =
                serde_json::to_vec_pretty(&self.dangling).map_err(|_| Error::InvalidSkill)?;
            CasFileWriter::update_data(paths, Path::new("dangling-skills.json"), |_| {
                Ok(queue.clone())
            })?;
        }
        Ok(())
    }
}

// The validated mount list retains TOML order. Extend only explicitly
// filtered mounts, leaving all unrelated siblings outside the inventory.
fn register_mounts(
    hub: &mut Config,
    existing: &[PathBuf],
    additions: BTreeMap<PathBuf, Vec<String>>,
) -> Result<(), Error> {
    let mut sources = hub
        .document()
        .get("skills")
        .and_then(|s| s.get("external_sources"))
        .and_then(Item::as_array_of_tables)
        .cloned()
        .unwrap_or_default();
    let mut used: BTreeSet<_> = sources
        .iter()
        .filter_map(|source| source.get("id")?.as_str())
        .map(str::to_ascii_lowercase)
        .collect();
    let mut next = 1;
    for (path, names) in additions {
        if let Some(index) = existing.iter().position(|mount| *mount == path) {
            let include = sources
                .get_mut(index)
                .and_then(|s| s.get_mut("include"))
                .and_then(Item::as_array_mut)
                .ok_or(Error::InvalidSkill)?;
            for name in names {
                include.push(name);
            }
        } else {
            let id = loop {
                let candidate = format!("adopted_{next}");
                next += 1;
                if used.insert(candidate.clone()) {
                    break candidate;
                }
            };
            let mut table = Table::new();
            table["id"] = value(id);
            table["path"] = value(path.to_str().ok_or(Error::InvalidSkill)?);
            table["include"] = value(names.into_iter().collect::<Array>());
            sources.push(table);
        }
    }
    hub.edit(|doc| doc["skills"]["external_sources"] = Item::ArrayOfTables(sources))?;
    Ok(())
}

// Describe the exact changed range, never print arbitrary skill body text.
fn drift_diff(
    notices: &mut Vec<String>,
    name: &str,
    a: &Candidate,
    b: &Candidate,
    old: &tree_hash::Tree,
    new: &tree_hash::Tree,
) -> Result<String, Error> {
    fn body(tree: &tree_hash::Tree) -> Result<&[u8], Error> {
        tree.get("SKILL.md")
            .and_then(Option::as_deref)
            .ok_or(Error::InvalidSkill)
    }
    let left = body(old)?;
    let right = body(new)?;
    let diff = if left == right {
        "Other files or mount paths differ.".into()
    } else {
        let lines = |b: &u8| *b == b'\n';
        let l = left.split_inclusive(lines);
        let r = right.split_inclusive(lines);
        let start = l.clone().zip(r.clone()).take_while(|(a, b)| a == b).count();
        let (lc, rc) = (l.clone().count(), r.clone().count());
        let end = l
            .rev()
            .zip(r.rev())
            .take(lc.min(rc) - start)
            .take_while(|(a, b)| a == b)
            .count();
        let (removed, added) = (lc - start - end, rc - start - end);
        format!("@@ -{},{removed} +{},{added} @@\n- {removed} lines (content redacted)\n+ {added} lines (content redacted)",start+1,start+1)
    };
    notices.push(format!("Drift in {name}. Resolve manually. Copies unchanged.\n--- {}/{name}/SKILL.md\n+++ {}/{name}/SKILL.md\n{diff}",a.label,b.label));
    Ok(diff)
}
