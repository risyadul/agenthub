//! Inventory and plan without probing link privileges or writing sources.
use crate::{
    config::{Config, ConfigError},
    fs::CasFileWriter,
    skills::{
        self, direct,
        linker::{self, Link, Tier},
        policies::{self, Field, Policy},
        tree_hash, State,
    },
    state::HarnessId,
    Error, HostPaths,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use toml_edit::Item;

pub struct Skill {
    pub source: PathBuf,
    pub external: bool,
    pub manual_only: bool,
    pub hide_from_menu: bool,
    pub targets: BTreeSet<HarnessId>,
}

pub fn mounts(paths: &HostPaths, hub: &Config) -> Result<Vec<PathBuf>, Error> {
    let mut result: Vec<PathBuf> = vec![];
    if let Some(sources) = hub
        .document()
        .get("skills")
        .and_then(|s| s.get("external_sources"))
    {
        for item in sources.as_array_of_tables().ok_or(Error::InvalidSkill)? {
            let raw = item
                .get("path")
                .and_then(Item::as_str)
                .ok_or(Error::InvalidSkill)?;
            let path = if let Some(tail) = raw.strip_prefix("~/") {
                paths.home()?.join(tail)
            } else {
                PathBuf::from(raw)
            };
            if !path.is_absolute()
                || path
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
                || !path.is_dir()
                || !skills::plain(&fs::symlink_metadata(&path)?)
            {
                return Err(Error::InvalidSkill);
            }
            let path = if let Ok(rel) = path.strip_prefix(paths.home()?) {
                let pinned = fs::canonicalize(paths.home()?)?.join(rel);
                direct(&pinned)?;
                pinned
            } else {
                fs::canonicalize(path)?
            };
            skills::disjoint(&path, paths.data_dir())?;
            skills::disjoint(&path, paths.config_dir())?;
            for other in &result {
                skills::disjoint(&path, other)?
            }
            result.push(path);
        }
    }
    Ok(result)
}

pub fn inventory(
    paths: &HostPaths,
    hub: &Config,
    enabled: &BTreeSet<HarnessId>,
) -> Result<BTreeMap<String, Skill>, Error> {
    let root = paths.config_dir().join("skills");
    direct(&root)?;
    let settings = hub.document().get("skills");
    let mut seen = BTreeSet::new();
    let mut result = BTreeMap::new();
    for dir in std::iter::once(root.clone()).chain(mounts(paths, hub)?) {
        if !dir.try_exists()? {
            continue;
        }
        for item in fs::read_dir(&dir)? {
            let entry = item?;
            let source = entry.path();
            let meta = fs::symlink_metadata(&source)?;
            if !skills::plain(&meta) {
                return Err(Error::InvalidSkill);
            }
            if !meta.is_dir() {
                continue;
            }
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| Error::InvalidSkill)?;
            skills::validate_name(&name)?;
            if !seen.insert(name.to_ascii_lowercase()) {
                return Err(ConfigError::Collision.into());
            }
            direct(&source)?;
            if !source.join("SKILL.md").is_file() {
                return Err(Error::InvalidSkill);
            }
            let options = settings.and_then(|s| {
                s.get("overrides")
                    .into_iter()
                    .chain(std::iter::once(s))
                    .filter_map(Item::as_table_like)
                    .flat_map(|t| t.iter())
                    .find(|(key, _)| key.eq_ignore_ascii_case(&name))
                    .map(|(_, v)| v)
            });
            let flag = |key: &str| {
                options
                    .and_then(|t| t.get(key))
                    .map_or(Ok(false), |v| v.as_bool().ok_or(Error::InvalidSkill))
            };
            let mut targets = enabled.clone();
            if let Some(list) = options.and_then(|t| t.get("harnesses")) {
                targets.clear();
                for value in list.as_array().ok_or(Error::InvalidSkill)? {
                    let id = match value.as_str() {
                        Some("claude") => HarnessId::Claude,
                        Some("codex") => HarnessId::Codex,
                        Some("antigravity") => HarnessId::Antigravity,
                        _ => return Err(Error::InvalidSkill),
                    };
                    if enabled.contains(&id) {
                        targets.insert(id);
                    }
                }
            }
            result.insert(
                name,
                Skill {
                    source,
                    external: dir != root,
                    manual_only: flag("manual_only")?,
                    hide_from_menu: flag("hide_from_menu")?,
                    targets,
                },
            );
        }
    }
    Ok(result)
}

struct Edit {
    path: PathBuf,
    old: Option<String>,
    new: Option<String>,
    remove_parent: bool,
}

impl Edit {
    fn apply(&self) -> Result<(), Error> {
        direct(&self.path)?;
        let parent = self.path.parent().ok_or(Error::InvalidSkill)?;
        if let Some(new) = &self.new {
            if !parent.try_exists()? {
                fs::create_dir(parent)?
            }
            CasFileWriter::default().update(&self.path, |raw| {
                direct(&self.path)?;
                if raw != self.old.as_deref().map(str::as_bytes) {
                    return Err(Error::ConcurrentWrite);
                }
                Ok(new.as_bytes().to_vec())
            })?
        } else {
            skills::remove_generated(
                &self.path,
                self.old.as_ref().ok_or(Error::InvalidState)?.as_bytes(),
            )?;
            if self.remove_parent && fs::read_dir(parent)?.next().is_none() {
                fs::remove_dir(parent)?
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Plan {
    pub after: State,
    pub notices: Vec<String>,
    pub diff: Vec<String>,
    edits: Vec<Edit>,
    hashes: BTreeMap<PathBuf, String>,
}

impl Plan {
    pub fn target(
        &mut self,
        before: &State,
        id: HarnessId,
        root: PathBuf,
        name: &str,
        source: &Path,
    ) {
        self.after.roots.insert(id, root);
        let tier = before
            .links
            .get(&id)
            .and_then(|m| m.get(name))
            .map_or(Tier::Symlink, |l| l.tier.clone());
        self.after.links.entry(id).or_default().insert(
            name.to_owned(),
            Link {
                source: source.to_owned(),
                tier,
            },
        );
    }

    /// Project policy edits into the copy hash before any filesystem mutation.
    pub fn source(
        &mut self,
        before: &State,
        name: &str,
        path: &Path,
        fields: &BTreeSet<Field>,
    ) -> Result<(), Error> {
        let mut tree = tree_hash::read(path)?;
        if !matches!(tree.get("SKILL.md"), Some(Some(_))) {
            return Err(Error::InvalidSkill);
        }
        let old = before.policies.get(name).cloned().unwrap_or_default();
        let mut next = [Policy::default(), Policy::default()];
        for (i, key) in ["SKILL.md", "agents/openai.yaml"].into_iter().enumerate() {
            let codex = i == 1;
            let keys: Vec<_> = fields
                .iter()
                .copied()
                .filter(|f| f.codex() == codex)
                .collect();
            if keys.is_empty() && old[i].fields.is_empty() {
                continue;
            }
            let file = tree_hash::native(path, key);
            direct(&file)?;
            let raw = match tree.get(key) {
                Some(Some(bytes)) => Some(
                    std::str::from_utf8(bytes)
                        .map_err(|_| Error::InvalidSkill)?
                        .to_owned(),
                ),
                None if !file.try_exists()? => None,
                _ => return Err(Error::InvalidSkill),
            };
            let (new, policy) = policies::render(
                raw.as_deref(),
                &old[i],
                &keys,
                codex,
                tree.contains_key("agents"),
            )?;
            next[i] = policy;
            if new != raw {
                let remove_parent = codex && new.is_none() && old[i].remove_agents();
                if let Some(bytes) = &new {
                    if codex {
                        tree.insert("agents".into(), None);
                    }
                    tree.insert(key.into(), Some(bytes.as_bytes().to_vec()));
                } else {
                    tree.remove(key);
                    if remove_parent && !tree.keys().any(|k| k.starts_with("agents/")) {
                        tree.remove("agents");
                    }
                }
                self.edits.push(Edit {
                    path: file,
                    old: raw,
                    new,
                    remove_parent,
                });
            }
        }
        if next.iter().any(|p| !p.fields.is_empty()) {
            self.after.policies.insert(name.into(), next);
        }
        self.hashes
            .insert(path.to_owned(), tree_hash::digest(&tree));
        Ok(())
    }

    pub fn check(&mut self, before: &State, rollback: bool) -> Result<(), Error> {
        if !rollback {
            for link in self.after.links.values_mut().flat_map(|m| m.values_mut()) {
                if let Tier::ManagedCopy { hash } = &mut link.tier {
                    hash.clone_from(self.hashes.get(&link.source).ok_or(Error::InvalidState)?);
                }
            }
        }
        for (&id, links) in &before.links {
            let root = before.roots.get(&id).ok_or(Error::InvalidState)?;
            for (name, link) in links {
                skills::validate_name(name)?;
                link.verify(&root.join(name))?;
                if self.after.links.get(&id).and_then(|m| m.get(name)) != Some(link) {
                    self.diff.push(format!("- {} skill {name}", id.name()));
                }
            }
        }
        for (&id, links) in &self.after.links {
            let root = self.after.roots.get(&id).ok_or(Error::InvalidState)?;
            for (name, link) in links {
                skills::validate_name(name)?;
                let prior = before.links.get(&id).and_then(|m| m.get(name));
                if prior.is_none() {
                    linker::absent(&root.join(name))?
                }
                if prior != Some(link) {
                    self.diff.push(format!("+ {} skill {name}", id.name()));
                }
            }
        }
        for name in before
            .policies
            .keys()
            .chain(self.after.policies.keys())
            .collect::<BTreeSet<_>>()
        {
            if before.policies.get(name) != self.after.policies.get(name) {
                self.diff.push(format!("~ skill policies {name}"));
            }
        }
        Ok(())
    }

    pub fn prepare(&mut self, paths: &HostPaths, before: &State) -> Result<(), Error> {
        for (&id, links) in &mut self.after.links {
            let root = &self.after.roots[&id];
            direct(root)?;
            for (name, link) in links {
                if before
                    .links
                    .get(&id)
                    .and_then(|m| m.get(name))
                    .is_some_and(|prior| prior.source == link.source)
                {
                    continue;
                }
                paths.create_harness_parent(&root.join(name))?;
                link.tier = linker::probe(&link.source, root)?;
                if let Tier::ManagedCopy { hash } = &mut link.tier {
                    if !link.source.starts_with(paths.config_dir()) {
                        return Err(Error::InvalidSkill);
                    }
                    hash.clone_from(&self.hashes[&link.source]);
                }
            }
        }
        Ok(())
    }

    pub fn apply(
        &self,
        paths: &HostPaths,
        before: &State,
        tx: &str,
        rollback: bool,
    ) -> Result<(), Error> {
        for edit in &self.edits {
            edit.apply()?;
            #[cfg(feature = "cas-test-hooks")]
            skills::interrupt()?;
        }
        for (&id, links) in &before.links {
            let root = &before.roots[&id];
            for (name, link) in links {
                if self.after.links.get(&id).and_then(|m| m.get(name)) == Some(link) {
                    continue;
                }
                let path = root.join(name);
                if let Tier::ManagedCopy { hash } = &link.tier {
                    if !rollback {
                        linker::copy(&path, &skills::backup(paths, tx, id, name)?, hash)?
                    }
                }
                link.remove(&path)?;
            }
        }
        for (&id, links) in &self.after.links {
            let root = &self.after.roots[&id];
            for (name, link) in links {
                if before.links.get(&id).and_then(|m| m.get(name)) == Some(link) {
                    continue;
                }
                let path = root.join(name);
                direct(root)?;
                paths.create_harness_parent(&path)?;
                if let Tier::ManagedCopy { hash } = &link.tier {
                    if rollback {
                        linker::copy(&skills::backup(paths, tx, id, name)?, &path, hash)?;
                        continue;
                    }
                }
                link.install(&path)?;
                #[cfg(feature = "cas-test-hooks")]
                skills::interrupt()?;
            }
        }
        Ok(())
    }
}
