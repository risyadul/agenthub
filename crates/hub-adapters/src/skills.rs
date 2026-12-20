//! Harness projections share one source tree and one reversible skill journal.
use crate::{antigravity, codex, CodexAdapter, HarnessAdapter, ADAPTERS};
use hub_core::{
    config::{Config, Kind},
    planner::skills::{inventory, mounts, Plan},
    skills::{self, direct, disjoint, harness_path, State},
    state::HarnessId::{self, *},
    Error, HostPaths,
};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

// Use the same pinned leaf for mount guards, planning and installation.
// A missing config is allowed only for callers that can run before init.
fn read_hub(paths: &HostPaths) -> Result<Option<Config>, Error> {
    let Some(bytes) = hub_core::adopt::read(&paths.config_dir().join("hub.toml"))? else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes).map_err(|_| Error::InvalidSkill)?;
    Ok(Some(Config::parse(Kind::Hub, text)?))
}

pub fn hub_config(paths: &HostPaths) -> Result<Config, Error> {
    read_hub(paths)?.ok_or(Error::ConcurrentWrite)
}

/// Run before even creating the process lock. Cover stale-file sweeps and
/// MCP aliases too, including rollback when a harness is no longer enabled.
pub fn guard_mounts(paths: &HostPaths) -> Result<(), Error> {
    if let Some(hub) = read_hub(paths)? {
        guard_config(paths, &hub)?;
    }
    Ok(())
}

pub fn guard_config(paths: &HostPaths, hub: &Config) -> Result<(), Error> {
    checked_mounts(paths, hub).map(drop)
}

fn checked_mounts(paths: &HostPaths, hub: &Config) -> Result<Vec<PathBuf>, Error> {
    let roots = mounts(paths, hub)?;
    for mount in &roots {
        for adapter in ADAPTERS {
            let file = adapter.canonical_target_path(paths)?;
            disjoint(mount, &file)?;
            if file.parent() == Some(mount.as_path()) {
                return Err(Error::InvalidSkill);
            }
            disjoint(mount, &harness_path(paths, adapter.skill_directory())?)?;
        }
        disjoint(mount, &harness_path(paths, ".gemini/config/skills.json")?)?;
    }
    Ok(roots)
}

/// Reload authorization independently of the frozen content digests.
/// A discovered mount can grant access to individual skills only.
struct ApprovedSources {
    owned: PathBuf,
    external: Vec<PathBuf>,
    hub: Config,
}

impl ApprovedSources {
    fn load(paths: &HostPaths) -> Result<Self, Error> {
        let hub = hub_config(paths)?;
        Ok(Self {
            owned: paths.config_dir().join("skills"),
            external: checked_mounts(paths, &hub)?,
            hub,
        })
    }

    fn contains(&self, name: &str, source: &Path) -> bool {
        if self.owned.join(name) == source {
            return true;
        }
        let Some(index) = self
            .external
            .iter()
            .position(|root| root.join(name) == source)
        else {
            return false;
        };
        let Some(include) = hub_core::planner::skills::mount_include(&self.hub, index) else {
            return true;
        };
        include
            .as_array()
            .is_some_and(|names| names.iter().any(|value| value.as_str() == Some(name)))
    }

    fn check_replacement(paths: &HostPaths, name: &str, source: &Path) -> Result<(), Error> {
        if !Self::load(paths)?.contains(name, source) {
            return Err(Error::PathChanged);
        }
        direct(source)
    }
}

fn config_path(paths: &HostPaths, id: HarnessId) -> Result<PathBuf, Error> {
    match id {
        Codex => {
            let target = CodexAdapter.target_path(paths)?;
            let home = paths.codex_home()?;
            let dir = if let Ok(rel) = home.strip_prefix(paths.home()?) {
                fs::canonicalize(paths.home()?)?.join(rel)
            } else {
                if home.is_symlink() {
                    return Err(Error::PathChanged);
                }
                paths.harness_destination(home)?
            };
            let expected = dir.join("config.toml");
            direct(&expected)?;
            if target != expected {
                return Err(Error::PathChanged);
            }
            Ok(target)
        }
        Antigravity => {
            let path = harness_path(paths, ".gemini/config/skills.json")?;
            for adapter in ADAPTERS {
                if adapter.canonical_target_path(paths)? == path {
                    return Err(Error::InvalidDestination);
                }
            }
            Ok(path)
        }
        _ => Err(Error::InvalidState),
    }
}

fn validate(paths: &HostPaths, state: &State) -> Result<(), Error> {
    for adapter in ADAPTERS {
        if let Some(root) = state.roots.get(&adapter.id()) {
            if *root != harness_path(paths, adapter.skill_directory())? {
                return Err(Error::PathChanged);
            }
        }
    }
    for (id, path) in [
        (Codex, &state.codex_config),
        (Antigravity, &state.gemini_config),
    ] {
        if let Some(path) = path {
            if config_path(paths, id)? != *path {
                return Err(Error::PathChanged);
            }
        }
    }
    // A data directory can be reused with a different XDG config root.
    // Never replay a policy inverse against a new same-named source.
    for name in state.policies.keys() {
        let source = paths.config_dir().join("skills").join(name);
        if !state
            .links
            .values()
            .any(|links| links.get(name).is_some_and(|link| link.source == source))
        {
            return Err(Error::PathChanged);
        }
    }
    for name in state
        .tracked_antigravity_excludes
        .iter()
        .chain(&state.tracked_codex_disables)
        .chain(state.policies.keys())
    {
        skills::validate_name(name)?;
    }
    Ok(())
}

use skills::read_file as read;

type Render = fn(Option<&[u8]>, &State, &mut State) -> Result<Option<Vec<u8>>, Error>;
fn manifests<'a>(old: &'a State, next: &'a State) -> Vec<(HarnessId, &'a Path, Render)> {
    let mut result: Vec<(HarnessId, &Path, Render)> = vec![];
    if let Some(path) = next.codex_config.as_ref().or(old.codex_config.as_ref()) {
        result.push((Codex, path, codex::disables));
    }
    if let Some(path) = next.gemini_config.as_ref().or(old.gemini_config.as_ref()) {
        result.push((Antigravity, path, antigravity::exclusions));
    }
    result
}

fn check_exclusions(
    paths: &HostPaths,
    old: &State,
    next: &State,
    rollback: bool,
) -> Result<(), Error> {
    for (id, names, dir) in [
        (Codex, &next.tracked_codex_disables, ".agents/skills"),
        (
            Antigravity,
            &next.tracked_antigravity_excludes,
            ".gemini/config/skills",
        ),
        (Codex, &next.tracked_antigravity_excludes, ".agents/skills"),
    ] {
        if names.is_empty() {
            continue;
        }
        let root = harness_path(paths, dir)?;
        for name in names {
            let path = root.join(name);
            if let Some(link) = old.links.get(&id).and_then(|links| links.get(name)) {
                link.verify_preflight(&path, rollback)?;
            } else {
                skills::linker::absent(&path)?
            }
        }
    }
    Ok(())
}

fn preflight(paths: &HostPaths, old: &State, plan: &mut Plan, rollback: bool) -> Result<(), Error> {
    validate(paths, old)?;
    validate(paths, &plan.after)?;
    for (id, path, render) in manifests(old, &plan.after.clone()) {
        skills::preflight_parent(path)?;
        let raw = read(path)?;
        if render(raw.as_deref(), old, &mut plan.after)? != raw {
            plan.diff.push(format!("~ {} skill exclusions", id.name()));
        }
    }
    check_exclusions(paths, old, &plan.after, rollback)?;
    plan.check(old, rollback)
}

pub fn plan(paths: &HostPaths, old: &State, enabled: &BTreeSet<HarnessId>) -> Result<Plan, Error> {
    let mut plan = project(paths, old, enabled)?;
    preflight(paths, old, &mut plan, false)?;
    Ok(plan)
}

/// A harness version probe can run while an editor revokes a mount or
/// narrows its include list. Check the whole batch before preparing even
/// the first link. The executor still checks each replacement at install.
pub fn verify_installations(paths: &HostPaths, before: &State, after: &State) -> Result<(), Error> {
    let approved = ApprovedSources::load(paths)?;
    for (id, links) in &after.links {
        let prior = before.links.get(id);
        for (name, link) in links {
            if prior.and_then(|installed| installed.get(name)) == Some(link) {
                continue;
            }
            if !approved.contains(name, &link.source) {
                return Err(Error::ConcurrentWrite);
            }
            direct(&link.source)?;
        }
    }
    Ok(())
}

/// Read the same desired assignments as sync without requiring an installable
/// destination. In particular, eject --copy-skills leaves standalone copies
/// that must not be overwritten or mistaken for managed links.
pub fn overview(
    paths: &HostPaths,
    old: &State,
    enabled: &BTreeSet<HarnessId>,
) -> Result<State, Error> {
    let mut plan = project(paths, old, enabled)?;
    validate(paths, old)?;
    validate(paths, &plan.after)?;
    plan.project_copies()?;
    Ok(plan.after)
}

fn project(paths: &HostPaths, old: &State, enabled: &BTreeSet<HarnessId>) -> Result<Plan, Error> {
    let hub = hub_config(paths)?;
    let sources = inventory(paths, &hub, enabled)?;
    // A dangling source with an active overlay has no safe policy inverse.
    // Reject before any harness (including MCP) can be committed.
    if old.policies.keys().any(|name| !sources.contains_key(name)) {
        return Err(Error::InvalidSkill);
    }
    let mut plan = Plan::default();
    for (name, skill) in &sources {
        let mut fields = BTreeSet::new();
        let mut warnings = vec![];
        for adapter in ADAPTERS {
            let id = adapter.id();
            if skill.targets.contains(&id) {
                let root = harness_path(paths, adapter.skill_directory())?;
                plan.target(old, id, root, name, &skill.source);
                adapter.skill_policy(skill, &mut fields, &mut warnings);
            }
        }
        if skill.external && (skill.manual_only || skill.hide_from_menu) {
            fields.clear();
            warnings.push("External mount is linked read-only in v0.1. manual_only and hide_from_menu overrides are not written. Exclude unsafe harnesses or copy into skills/.".into());
        }
        for warning in warnings {
            plan.notices.push(format!("{name}: {warning}"))
        }
        if skill.external && old.policies.contains_key(name) {
            return Err(Error::SkillConflict);
        }
        plan.source(old, name, &skill.source, &fields)?;
        if enabled.contains(&Antigravity)
            && skill.targets.contains(&Codex)
            && !skill.targets.contains(&Antigravity)
        {
            plan.after.tracked_antigravity_excludes.insert(name.clone());
            plan.after.gemini_config = Some(config_path(paths, Antigravity)?);
        }
        if enabled.contains(&Codex) && !skill.targets.contains(&Codex) {
            plan.after.tracked_codex_disables.insert(name.clone());
            plan.after.codex_config = Some(config_path(paths, Codex)?);
        }
    }
    Ok(plan)
}

pub fn inverse(paths: &HostPaths, old: &State, restore: &State, tx: &str) -> Result<Plan, Error> {
    validate(paths, old)?;
    validate(paths, restore)?;
    let mut plan = Plan::default();
    plan.after = restore.clone();
    plan.after.policies.clear();
    let approved = ApprovedSources::load(paths)?;
    for name in old
        .policies
        .keys()
        .chain(restore.policies.keys())
        .collect::<BTreeSet<_>>()
    {
        let fields = restore
            .policies
            .get(name)
            .into_iter()
            .flatten()
            .flat_map(|p| p.fields.keys().copied())
            .collect();
        plan.source(old, name, &approved.owned.join(name), &fields)?;
    }
    for (&id, links) in &restore.links {
        for (name, link) in links {
            skills::validate_name(name)?;
            if !approved.contains(name, &link.source) {
                return Err(Error::InvalidSkill);
            }
            direct(&link.source)?;
            if !link.source.join("SKILL.md").is_file() {
                return Err(Error::InvalidSkill);
            }
            skills::tree_hash::tree_hash(&link.source)?;
            if let skills::linker::Tier::ManagedCopy { hash } = &link.tier {
                if old.links.get(&id).and_then(|m| m.get(name)) != Some(link)
                    && skills::tree_hash::tree_hash(&skills::backup(paths, tx, id, name)?)? != *hash
                {
                    return Err(Error::SkillConflict);
                }
            }
        }
    }
    preflight(paths, old, &mut plan, true)?;
    if plan.after != *restore {
        return Err(Error::SkillConflict);
    }
    Ok(plan)
}

/// Freeze only installed links. Keep native exclusions and policy files in
/// place, and use the normal pinned, recoverable copy transaction.
pub fn detach(paths: &HostPaths, old: &State) -> Result<skills::Change, Error> {
    validate(paths, old)?;
    let approved = ApprovedSources::load(paths)?;
    let mut after = old.clone();
    for (id, links) in &mut after.links {
        let root = old.roots.get(id).ok_or(Error::InvalidState)?;
        for (name, link) in links {
            skills::validate_name(name)?;
            link.verify(&root.join(name))?;
            if matches!(link.tier, skills::linker::Tier::ManagedCopy { .. }) {
                continue;
            }
            skills::preflight_parent(&root.join(name))?;
            if !approved.contains(name, &link.source) {
                return Err(Error::InvalidSkill);
            }
            direct(&link.source)?;
            if read(&link.source.join("SKILL.md"))?.is_none() {
                return Err(Error::InvalidSkill);
            }
            link.tier = skills::linker::Tier::ManagedCopy {
                hash: skills::tree_hash::tree_hash(&link.source)?,
            };
        }
    }
    check_exclusions(paths, old, &after, false)?;
    change(old.clone(), after, None)
}

/// External editors do not hold the hub lock. A version probe can take long
/// enough for a link or its contents to change after the revision check.
/// Never replace the approved digest with a fresh one.
pub fn verify_detach(paths: &HostPaths, change: &skills::Change) -> Result<(), Error> {
    use skills::linker::Tier;
    validate(paths, &change.before)?;
    let approved = ApprovedSources::load(paths)?;
    for (id, links) in &change.before.links {
        let root = change.before.roots.get(id).ok_or(Error::InvalidState)?;
        let after = change.after.links.get(id).ok_or(Error::InvalidState)?;
        for (name, link) in links {
            link.verify(&root.join(name))?;
            if matches!(link.tier, Tier::ManagedCopy { .. }) {
                continue;
            }
            let frozen = after.get(name).ok_or(Error::InvalidState)?;
            let Tier::ManagedCopy { hash } = &frozen.tier else {
                return Err(Error::InvalidState);
            };
            if frozen.source != link.source || !approved.contains(name, &frozen.source) {
                return Err(Error::ConcurrentWrite);
            }
            direct(&link.source)?;
            if skills::tree_hash::tree_hash(&link.source)? != *hash {
                return Err(Error::ConcurrentWrite);
            }
        }
    }
    Ok(())
}

mod transaction;
pub use transaction::{change, commit, recover};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_excludes_preserve_unrelated_tokens_and_ownership() {
        let raw =
            br#"{ "entries": {"n":1.234E+12}, "include_only":["other"], "exclude":["user"] }"#;
        let mut new = State::default();
        new.tracked_antigravity_excludes
            .extend(["user".into(), "demo".into()]);
        let bytes = antigravity::exclusions(Some(raw), &State::default(), &mut new)
            .unwrap()
            .unwrap();
        assert_eq!(
            new.tracked_antigravity_excludes,
            BTreeSet::from(["demo".into()])
        );
        assert_eq!(
            antigravity::exclusions(Some(&bytes), &new, &mut State::default())
                .unwrap()
                .unwrap(),
            raw
        );
        for bad in [
            r#"{"exclude": ["u",]}"#,
            r#"{"exclude": [], "exclude":[]}"#,
            r#"{/*comment*/}"#,
        ] {
            assert!(antigravity::exclusions(
                Some(bad.as_bytes()),
                &State::default(),
                &mut State::default()
            )
            .is_err());
        }
    }

    #[test]
    fn codex_cst_roundtrip() {
        for raw in [
            "# note\n[[skills.config]]\nname='user' # stay\nenabled=false\n",
            "# settings\r\n[ui]\r\nmode='basic' # keep",
        ] {
            let mut new = State::default();
            new.tracked_codex_disables.insert("demo".into());
            let bytes = codex::disables(Some(raw.as_bytes()), &State::default(), &mut new)
                .unwrap()
                .unwrap();
            assert!(bytes.starts_with(raw.as_bytes()));
            assert_eq!(
                codex::disables(Some(&bytes), &new, &mut State::default())
                    .unwrap()
                    .unwrap(),
                raw.as_bytes()
            );
        }
    }
}
