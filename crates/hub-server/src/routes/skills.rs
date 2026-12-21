use super::*;
use axum::body::Bytes;
use axum::extract::State;
use hub_adapters::ADAPTERS;
use hub_core::{
    adopt::read,
    planner::skills::inventory,
    redact,
    skills::{policies::Field, validate_name},
};
use serde::Deserialize;
use serde_json::json;
use toml_edit::{value, Table};

pub(super) async fn list(State(app): State<App>) -> Reply {
    blocking(move || snapshot(&app.paths)).await
}

fn snapshot(paths: &HostPaths) -> Result<Value, Error> {
    let files = Configs::open(paths, false)?;
    let mut rows = vec![];
    for (name, skill) in inventory(paths, &files.hub.config, &files.enabled)? {
        let mut warnings = vec![];
        let mut effective = vec![];
        for adapter in ADAPTERS {
            let id = adapter.id();
            let mut fields = BTreeSet::new();
            if skill.targets.contains(&id) {
                adapter.skill_policy(&skill, &mut fields, &mut warnings);
            }
            if skill.external {
                fields.clear();
            }
            effective.push(json!({
                "id": id, "enabled": skill.targets.contains(&id),
                "manual_only": fields.contains(&Field::AllowImplicitInvocation)
                    || fields.contains(&Field::DisableModelInvocation),
                "hide_from_menu": fields.contains(&Field::DisableSlashCommand)
                    || fields.contains(&Field::UserInvocable)
            }));
        }
        if skill.external {
            warnings.push(
                "Read-only mount. Overrides cannot change the source policies in v0.1.".into(),
            );
        }
        rows.push(json!({
            "name": name, "external": skill.external, "manual_only": skill.manual_only,
            "hide_from_menu": skill.hide_from_menu, "harnesses": skill.targets,
            "effective": effective, "warnings": warnings
        }));
    }
    let queue = read(&paths.data_dir().join("dangling-skills.json"))?
        .map(|b| serde_json::from_slice::<Vec<(String, String)>>(&b))
        .transpose()
        .map_err(|_| Error::InvalidSkill)?
        .unwrap_or_default();
    for (root, name) in &queue {
        if !matches!(
            root.as_str(),
            "claude" | "agents" | "antigravity" | "gemini-cli" | "codex"
        ) {
            return Err(Error::InvalidSkill);
        }
        validate_name(name)?;
    }
    Ok(redact::json(
        &json!({"skills":rows,"enabled":files.enabled,"dangling":queue}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    name: String,
    harnesses: Option<Vec<HarnessId>>,
    manual_only: Option<bool>,
    hide_from_menu: Option<bool>,
}

pub(super) async fn change(State(app): State<App>, body: Bytes) -> Reply {
    let patch: Patch = decode(&body)?;
    blocking(move || {
        let paths = &app.paths;
        let mut files = Configs::open(paths, true)?;
        validate_name(&patch.name)?;
        let all = ADAPTERS.iter().map(|a| a.id()).collect();
        let before = inventory(paths, &files.hub.config, &all)?
            .remove(&patch.name)
            .ok_or(Error::InvalidSkill)?
            .targets;
        if patch
            .harnesses
            .iter()
            .flatten()
            .any(|id| !files.enabled.contains(id))
        {
            return Err(Error::InvalidSkill);
        }
        files.hub.config.edit(|doc| {
            let skills = doc
                .entry("skills")
                .or_insert(Item::Table(Table::new()))
                .as_table_like_mut()
                .unwrap();
            let existing = |table: &dyn TableLike| {
                table
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(&patch.name))
                    .map(|(k, _)| k.to_owned())
            };
            let direct =
                existing(skills).filter(|key| key != "overrides" && key != "external_sources");
            let options = if let Some(key) = direct {
                child(skills, &key)
            } else {
                let overrides = child(skills, "overrides");
                let key = existing(overrides).unwrap_or_else(|| patch.name.clone());
                child(overrides, &key)
            };
            if let Some(ids) = &patch.harnesses {
                retarget(options, &before, &files.enabled, ids);
            }
            for (key, flag) in [
                ("manual_only", patch.manual_only),
                ("hide_from_menu", patch.hide_from_menu),
            ] {
                if let Some(v) = flag {
                    set(options, key, value(v));
                }
            }
        })?;
        inventory(paths, &files.hub.config, &files.enabled)?;
        files.save(paths)
    })
    .await
}
