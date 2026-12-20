//! The original directories stay in place. Register verified copies using
//! the normal managed-copy tier, with a single new canonical source.
use super::names;
use crate::{
    config::Config,
    fs::CasFileWriter,
    planner::skills::mounts,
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
use toml_edit::{value, Array, ArrayOfTables, Item, Table};

struct Candidate {
    root: PathBuf,
    source: PathBuf,
    target: Option<HarnessId>,
    label: &'static str,
    external: bool,
}
#[derive(Default)]
pub struct Skills {
    copies: Vec<(PathBuf, PathBuf, String)>,
    claims: State,
    dangling: BTreeSet<(&'static str, String)>,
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
        let mut plan = Self::default();
        let mut groups: BTreeMap<String, Vec<Candidate>> = BTreeMap::new();
        let roots = roots(paths)?;
        let existing = mounts(paths, hub)?;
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
                let entry = dir.entry(&leaf)?;
                let path = root.join(name);
                let external = entry.kind == Kind::Link;
                let source = match entry.kind {
                    Kind::File => continue,
                    Kind::Directory => path,
                    Kind::Link => {
                        let dest = dir.read_link(&leaf)?;
                        dir.check(&leaf, entry)?;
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
                            plan.dangling.insert((label, name.to_owned()));
                            plan.notices.push(format!("{label} {name} dangling link queued for cleanup. Review before removal."));
                            continue;
                        }
                        if !dest.is_absolute()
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
        let mut mounts: BTreeMap<PathBuf, Array> = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for (name, candidates) in groups {
            if !seen.insert(name.to_ascii_lowercase()) {
                return Err(Error::SkillConflict);
            }
            let local = paths.config_dir().join("skills").join(&name);
            skills::direct(&local)?;
            if local.try_exists()? || existing.iter().any(|m| m.join(&name).exists()) {
                plan.notices.push(format!(
                    "{name} already present in the hub. Copies unchanged."
                ));
                continue;
            }
            let first = &candidates[0];
            let tree = tree_hash::import_tree(&first.source)?;
            let mut drift = false;
            for other in &candidates[1..] {
                let next = tree_hash::import_tree(&other.source)?;
                if tree != next
                    || (first.external || other.external) && first.source != other.source
                {
                    drift = true;
                    drift_diff(&mut plan.notices, &name, first, other, &tree, &next)?;
                }
            }
            if drift {
                continue;
            }
            let hash = tree_hash::digest(&tree);
            let source = if first.external {
                let parent = first.source.parent().ok_or(Error::InvalidSkill)?;
                mounts.entry(parent.to_owned()).or_default().push(&name);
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
            let mut targets = BTreeSet::new();
            for c in candidates {
                let Some(id) = c.target.filter(|h| enabled.contains(h)) else {
                    continue;
                };
                targets.insert(id);
                let tier = if c.external {
                    Tier::Symlink
                } else {
                    Tier::ManagedCopy { hash: hash.clone() }
                };
                let link = Link {
                    source: source.clone(),
                    tier,
                };
                link.verify(&c.root.join(&name))?;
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
        if !mounts.is_empty() {
            hub.edit(|doc| {
                let sources = doc["skills"]
                    .as_table_mut()
                    .unwrap()
                    .entry("external_sources")
                    .or_insert(Item::ArrayOfTables(ArrayOfTables::new()))
                    .as_array_of_tables_mut()
                    .unwrap();
                for (mount, include) in mounts {
                    let mut table = Table::new();
                    table["id"] = value(format!("adopted_{}", sources.len() + 1));
                    table["path"] = value(mount.to_string_lossy().as_ref());
                    table["include"] = value(include);
                    sources.push(table);
                }
            })?;
        }
        Ok(plan)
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

// Describe the exact changed range, never print arbitrary skill body text.
fn drift_diff(
    notices: &mut Vec<String>,
    name: &str,
    a: &Candidate,
    b: &Candidate,
    old: &tree_hash::Tree,
    new: &tree_hash::Tree,
) -> Result<(), Error> {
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
    Ok(())
}
