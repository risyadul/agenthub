//! Pure reconciliation over adapter-normalized entries. Plans may hold
//! untrusted on-disk data. Only expose the redacted preview to callers.
pub mod skills;
use crate::{
    config::validate_id,
    redact,
    state::{
        canonical_hash, safe_entry, Choice, Edit, Entries, FilePatch, HarnessId, Owner, Ownership,
    },
    Error,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

#[derive(Clone, Copy, Serialize)]
pub enum ReloadRequirement {
    RestartSession,
    ReconnectMcp,
    RestartPanel,
}

#[derive(Clone)]
pub enum Resolution {
    Takeover,
    Rename(String),
    Exclude,
}

impl std::str::FromStr for Resolution {
    type Err = Error;
    fn from_str(input: &str) -> Result<Self, Error> {
        match input {
            "takeover" => Ok(Self::Takeover),
            "exclude" => Ok(Self::Exclude),
            _ => {
                let name = input
                    .strip_prefix("rename:")
                    .ok_or(Error::InvalidCollision)?;
                validate_id(name)?;
                Ok(Self::Rename(name.into()))
            }
        }
    }
}

pub struct Collision {
    /// Choices are keyed by the desired server ID, even after a rename.
    source: String,
    /// Exact spelling in the harness, used for preview correlation.
    live: String,
}

impl Collision {
    /// For routing a CLI choice only. Use DisplayNames for user-facing labels.
    pub fn source_key(&self) -> String {
        self.source.to_ascii_lowercase()
    }
}

#[derive(Serialize)]
pub struct CollisionLabels<'a> {
    pub source: &'a str,
    pub live: &'a str,
}

impl std::fmt::Display for CollisionLabels<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "FIRST_SYNC_COLLISION {} (source {})",
            self.live, self.source
        )
    }
}

pub struct Plan {
    pub patch: FilePatch,
    pub collisions: Vec<Collision>,
    pub reload: ReloadRequirement,
}

impl Plan {
    pub fn changed(&self) -> bool {
        !self.patch.edits.is_empty() || self.patch.before != self.patch.after
    }
    pub fn unsafe_for_backup(&self) -> bool {
        self.patch.edits.iter().any(|(key, edit)| {
            edit.previous
                .as_ref()
                .is_some_and(|v| !self.patch.trusted_previous(key, v))
                || edit
                    .previous
                    .iter()
                    .chain(&edit.new)
                    .any(|v| !safe_entry(v))
        })
    }
}

pub struct Target<'a> {
    pub harness: HarnessId,
    pub path: PathBuf,
    pub mutable: &'a [&'a str],
    pub entries: &'a Entries,
    pub ownership: &'a Ownership,
    pub reload: ReloadRequirement,
}

fn preserve_mutable(new: &mut Value, live: Option<&Value>, mutable: &[&str]) {
    if let (Some(obj), Some(live)) = (new.as_object_mut(), live) {
        for key in mutable {
            if let Some(v) = live.get(key) {
                obj.insert(key.to_string(), v.clone());
            } else {
                obj.shift_remove(*key);
            }
        }
    }
}

impl Target<'_> {
    fn bind_ownership(&self, after: &mut Ownership, edited: bool) {
        if after.keys.is_empty() && after.choices.is_empty() {
            after.harness = None;
        } else if after != self.ownership || edited {
            after.harness = Some(self.harness);
        }
    }

    pub fn sync(
        self,
        desired: Entries,
        choices: &BTreeMap<String, Resolution>,
    ) -> Result<Plan, Error> {
        let mut after = self.ownership.clone();
        let mut edits = BTreeMap::new();
        let mut collisions = vec![];
        let mut wanted = BTreeMap::new();
        let mut unresolved = BTreeSet::new();
        let mut used = BTreeSet::new();
        for (source, mut value) in desired {
            let id = source.to_ascii_lowercase();
            let resolution = choices.get(&id);
            if resolution.is_some() {
                used.insert(id.clone());
            }
            match resolution {
                Some(Resolution::Rename(alias)) => {
                    validate_id(alias)?;
                    after
                        .choices
                        .insert(id.clone(), Choice::Rename(alias.clone()));
                }
                Some(Resolution::Exclude) => {
                    after.choices.insert(id.clone(), Choice::Exclude);
                }
                Some(Resolution::Takeover) => {
                    after.choices.remove(&id);
                }
                None => (),
            }
            let (name, alias_source) = match after.choices.get(&id) {
                Some(Choice::Exclude) => continue,
                Some(Choice::Rename(alias)) => (alias, Some(id.clone())),
                None => (&source, None),
            };
            if wanted
                .insert(name.to_ascii_lowercase(), id.clone())
                .is_some()
            {
                return Err(Error::InvalidCollision);
            }
            let mut matches = self
                .entries
                .keys()
                .filter(|k| k.eq_ignore_ascii_case(name))
                .peekable();
            // Repair a removed takeover using the original on-disk spelling.
            let key = matches
                .next()
                .or_else(|| {
                    self.ownership
                        .keys
                        .keys()
                        .find(|k| k.eq_ignore_ascii_case(name))
                })
                .unwrap_or(name)
                .clone();
            let live = self.entries.get(&key);
            let owned = self.ownership.keys.get(&key);
            if matches.peek().is_some()
                || (live.is_some()
                    && owned.is_none()
                    && !matches!(resolution, Some(Resolution::Takeover)))
            {
                unresolved.insert(name.to_ascii_lowercase());
                for live in std::iter::once(key).chain(matches.cloned()) {
                    collisions.push(Collision {
                        source: source.clone(),
                        live,
                    });
                }
                continue;
            }
            preserve_mutable(&mut value, live, self.mutable);
            let hash = canonical_hash(&value, self.mutable);
            // Reassignment is reversible even when the native shim and
            // credential references are identical. Record a CAS edit for
            // that key so later changes also invalidate this inverse.
            if live == Some(&value)
                && owned.is_some_and(|o| o.sha256 == hash && o.alias_source == alias_source)
                && self
                    .ownership
                    .logical_name(&key)
                    .is_ok_and(|s| s.eq_ignore_ascii_case(&source))
            {
                continue;
            }
            after.keys.insert(
                key.clone(),
                Owner {
                    alias_source,
                    sha256: hash,
                    last_tx: String::new(),
                },
            );
            edits.insert(
                key,
                Edit {
                    previous: live.cloned(),
                    new: Some(value),
                    secret_refs: vec![],
                },
            );
        }
        if used.len() != choices.len() {
            return Err(Error::InvalidCollision);
        }
        // Wait until all desired names have been resolved. Removing a
        // choice earlier would make duplicate detection depend on order.
        after.choices.retain(|source, choice| match choice {
            Choice::Rename(alias) => wanted
                .get(&alias.to_ascii_lowercase())
                .is_none_or(|id| id == source),
            Choice::Exclude => true,
        });
        for key in self.ownership.keys.keys() {
            if unresolved.contains(&key.to_ascii_lowercase())
                || wanted.contains_key(&key.to_ascii_lowercase())
                    && (edits.contains_key(key) || self.entries.contains_key(key))
            {
                continue;
            }
            after.keys.remove(key);
            // The old spelling can already be gone. This is an ownership
            // change only, never a second edit of a case-equivalent key.
            if !self.entries.contains_key(key) {
                continue;
            }
            edits.insert(
                key.clone(),
                Edit {
                    previous: self.entries.get(key).cloned(),
                    new: None,
                    secret_refs: vec![],
                },
            );
        }
        self.bind_ownership(&mut after, !edits.is_empty());
        Ok(Plan {
            patch: FilePatch {
                path: self.path,
                harness: self.harness,
                edits,
                before: self.ownership.clone(),
                after,
                codex_layout: None,
            },
            collisions,
            reload: self.reload,
        })
    }

    /// Invert only keys owned by this transaction. Reject stale inverses
    /// rather than wiping out a more recent sync of the same server.
    pub fn rollback(self, patch: &FilePatch) -> Result<Plan, Error> {
        if patch.path != self.path || patch.harness != self.harness {
            return Err(Error::PathChanged);
        }
        let mut after = self.ownership.clone();
        let mut edits = BTreeMap::new();
        for (key, edit) in &patch.edits {
            // Recorded takeover inverses already contain placeholders.
            // Never resolve backup references for an ordinary rollback.
            let live = self.entries.get(key);
            let hash = |value: &Value| canonical_hash(value, self.mutable);
            if after.keys.get(key) != patch.after.keys.get(key)
                || live.map(hash) != edit.new.as_ref().map(hash)
                || self
                    .entries
                    .keys()
                    .any(|k| k != key && k.eq_ignore_ascii_case(key))
            {
                return Err(Error::StaleTransaction);
            }
            let mut new = edit.previous.clone();
            if let Some(v) = &mut new {
                preserve_mutable(v, live, self.mutable);
            }
            edits.insert(
                key.clone(),
                Edit {
                    previous: live.cloned(),
                    new,
                    secret_refs: vec![],
                },
            );
        }
        for key in patch.before.keys.keys().chain(patch.after.keys.keys()) {
            if patch.before.keys.get(key) == patch.after.keys.get(key) {
                continue;
            }
            if self.ownership.keys.get(key) != patch.after.keys.get(key)
                || (!patch.edits.contains_key(key) && self.entries.contains_key(key))
            {
                return Err(Error::StaleTransaction);
            }
            match patch.before.keys.get(key) {
                Some(owner) => {
                    after.keys.insert(key.clone(), owner.clone());
                }
                None => {
                    after.keys.remove(key);
                }
            }
        }
        for id in patch
            .before
            .choices
            .keys()
            .chain(patch.after.choices.keys())
        {
            if patch.before.choices.get(id) == patch.after.choices.get(id) {
                continue;
            }
            if self.ownership.choices.get(id) != patch.after.choices.get(id) {
                return Err(Error::StaleTransaction);
            }
            match patch.before.choices.get(id) {
                Some(choice) => {
                    after.choices.insert(id.clone(), choice.clone());
                }
                None => {
                    after.choices.remove(id);
                }
            }
        }
        self.bind_ownership(&mut after, !edits.is_empty());
        Ok(Plan {
            patch: FilePatch {
                path: self.path,
                harness: self.harness,
                edits,
                before: self.ownership.clone(),
                after,
                codex_layout: patch.codex_layout.clone().map(|mut layout| {
                    layout.restoring = true;
                    layout
                }),
            },
            collisions: vec![],
            reload: self.reload,
        })
    }
}

/// Recheck touched entries against each live CAS snapshot. A sibling
/// change is harmless. A new collision or changed inverse is not.
pub fn patched(
    mut entries: Entries,
    patch: &FilePatch,
    mutable: &[&str],
) -> Result<Entries, Error> {
    if patch
        .required_absences()
        .any(|key| entries.contains_key(key))
    {
        return Err(Error::ConcurrentWrite);
    }
    for (key, edit) in &patch.edits {
        // Updates merge the live toggles below. Deletion has no surviving
        // object, so its journal must match even mutable fields. A changed
        // or removed toggle requires a fresh plan and inverse.
        let ignored = if edit.new.is_some() { mutable } else { &[] };
        let hash = |v: &Value| canonical_hash(v, ignored);
        if entries.get(key).map(hash) != edit.previous.as_ref().map(hash)
            || entries.keys().any(|name| {
                name != key && name.eq_ignore_ascii_case(key) && !patch.edits.contains_key(name)
            })
        {
            return Err(Error::ConcurrentWrite);
        }
        if let Some(mut new) = edit.new.clone() {
            preserve_mutable(&mut new, entries.get(key), mutable);
            entries.insert(key.clone(), new);
        } else {
            entries.remove(key);
        }
    }
    Ok(entries)
}

/// Use a single sorted namespace for both diff sides, including removed
/// owners. Reserve the placeholder prefix even for arbitrary external keys.
pub struct DisplayNames(BTreeMap<String, String>);

impl DisplayNames {
    pub fn new(entries: &Entries, patch: &FilePatch, collisions: &[Collision]) -> Self {
        let keys: BTreeSet<_> = entries
            .keys()
            .chain(patch.edits.keys())
            .chain(patch.before.keys.keys())
            .chain(collisions.iter().map(|c| &c.source))
            .collect();
        let mut index = 0;
        Self(
            keys.into_iter()
                .map(|key| {
                    let display = if key.starts_with(redact::MASK) || redact::text(key) != *key {
                        index += 1;
                        format!("{}#{index}", redact::MASK)
                    } else {
                        key.clone()
                    };
                    (key.clone(), display)
                })
                .collect(),
        )
    }

    pub fn collision(&self, collision: &Collision) -> CollisionLabels<'_> {
        CollisionLabels {
            source: self.get(&collision.source),
            live: self.get(&collision.live),
        }
    }

    pub fn get(&self, key: &str) -> &str {
        &self.0[key]
    }

    pub fn preview(&self, entries: &Entries) -> Value {
        let entries: serde_json::Map<String, Value> = entries
            .iter()
            .map(|(name, entry)| {
                (
                    self.get(name).to_owned(),
                    crate::state::redacted_entry(entry),
                )
            })
            .collect();
        json!({"mcpServers":entries})
    }

    pub fn json_diff(&self, before: &Entries, after: &Entries, name: &str) -> String {
        let render = |entries| format!("{:#}\n", self.preview(entries));
        Self::unified(&render(before), &render(after), name)
    }

    pub fn unified(before: &str, after: &str, name: &str) -> String {
        similar::TextDiff::from_lines(before, after)
            .unified_diff()
            .context_radius(10)
            .header(name, name)
            .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn toggles_and_nested_order_are_not_drift() {
        let a = json!({"enabled":true,"nested":{"a":1,"b":2}});
        let b = json!({"nested":{"b":2,"a":1},"enabled":false});
        assert_eq!(
            canonical_hash(&a, &["enabled"]),
            canonical_hash(&b, &["enabled"])
        );
        assert_ne!(canonical_hash(&a, &[]), canonical_hash(&b, &[]));
    }

    #[test]
    fn cas_rebases_siblings_and_toggles_but_not_new_collisions() {
        let live = Entries::from([("a".into(), json!({"command":"old","enabled":true}))]);
        let owner = Ownership::default();
        let plan = Target {
            harness: HarnessId::Codex,
            path: "test".into(),
            mutable: &["enabled"],
            entries: &live,
            ownership: &owner,
            reload: ReloadRequirement::RestartSession,
        }
        .sync(
            Entries::from([("a".into(), json!({"command":"new"}))]),
            &BTreeMap::from([("a".into(), Resolution::Takeover)]),
        )
        .unwrap();
        let mut concurrent = live;
        concurrent.get_mut("a").unwrap()["enabled"] = false.into();
        concurrent.insert("b".into(), json!({"command":"sibling"}));
        let result = patched(concurrent.clone(), &plan.patch, &["enabled"]).unwrap();
        assert_eq!(result["a"], json!({"command":"new","enabled":false}));
        assert_eq!(result["b"], concurrent["b"]);
        concurrent.insert("A".into(), json!({}));
        assert!(patched(concurrent, &plan.patch, &["enabled"]).is_err());
    }
}
