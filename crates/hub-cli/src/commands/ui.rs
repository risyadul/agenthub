use super::{recover_store, HarnessId, Session, Store};
use clap::{Arg, ArgAction, ArgMatches, Command};
use hub_core::{
    skills::{policies::Field, State},
    Error, HostPaths,
};
use hub_server::{
    dto::{Harness, Overview},
    Options,
};
use std::{collections::BTreeSet, time::Duration};

fn duration(input: &str) -> Result<Duration, String> {
    let (number, unit) = match input.as_bytes().last() {
        Some(b'm') => (&input[..input.len() - 1], 60),
        Some(b'h') => (&input[..input.len() - 1], 3600),
        _ => (input.strip_suffix('s').unwrap_or(input), 1),
    };
    number
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(unit))
        .filter(|&s| s > 0)
        .map(Duration::from_secs)
        .ok_or_else(|| "Expected a positive duration such as 30s, 15m or 1h".into())
}

pub fn command() -> Command {
    Command::new("ui")
        .about("Open the local Relay dashboard")
        .arg(
            Arg::new("browser")
                .long("browser")
                .value_name("APP|none")
                .help("Override AGENTHUB_BROWSER or the default web browser"),
        )
        .arg(
            Arg::new("no-open")
                .long("no-open")
                .action(ArgAction::SetTrue)
                .help("Print a one-time code without launching a browser"),
        )
        .arg(
            Arg::new("print-token")
                .long("print-token")
                .action(ArgAction::SetTrue)
                .help("Print a fresh one-time code for a new tab"),
        )
        .arg(
            Arg::new("idle-timeout")
                .long("idle-timeout")
                .default_value("15m")
                .value_parser(duration),
        )
        .arg(
            Arg::new("keep-alive")
                .long("keep-alive")
                .action(ArgAction::SetTrue)
                .conflicts_with("idle-timeout")
                .help("Disable automatic shutdown"),
        )
}

pub fn run(paths: HostPaths, args: &ArgMatches) -> Result<u8, Error> {
    let browser = if args.get_flag("no-open") || args.get_flag("print-token") {
        Some("none".into())
    } else {
        args.get_one::<String>("browser")
            .cloned()
            .or_else(|| std::env::var("AGENTHUB_BROWSER").ok())
    };
    let idle =
        (!args.get_flag("keep-alive")).then(|| *args.get_one::<Duration>("idle-timeout").unwrap());
    hub_server::run(
        paths.for_dashboard(),
        Options { browser, idle },
        overview,
        super::adopt::dashboard,
        super::review::dashboard,
    )?;
    Ok(0)
}

// Compare typed skill state rather than parsing human-readable diffs.
// Only a skill name may enter the dashboard, never its source or file body.
fn assignments(
    id: HarnessId,
    before: &State,
    after: &State,
    pending: &mut BTreeSet<String>,
) -> Result<Vec<String>, Error> {
    let old = before.links.get(&id);
    let new = after.links.get(&id);
    let fields: &[Field] = match id {
        HarnessId::Claude => &[Field::DisableModelInvocation, Field::UserInvocable],
        HarnessId::Codex => &[Field::AllowImplicitInvocation],
        HarnessId::Antigravity => &[Field::DisableSlashCommand],
    };
    for name in old.into_iter().flat_map(|links| links.keys()) {
        hub_core::skills::validate_name(name)?;
        if !new.is_some_and(|links| links.contains_key(name)) {
            pending.insert(format!("Skill · {name}"));
        }
    }
    let mut assigned = Vec::new();
    for (name, link) in new.into_iter().flatten() {
        assigned.push(name.clone());
        let policy = |state: &State, field: &Field| {
            state.policies.get(name)?[usize::from(field.codex())]
                .fields
                .get(field)
                .copied()
        };
        // Compare a previously managed assignment with the live entry too.
        // A dangling or replaced link cannot be reported as in sync.
        let root = after.roots.get(&id).ok_or(Error::InvalidState)?;
        if old.and_then(|m| m.get(name)) != Some(link)
            || link.verify(&root.join(name)).is_err()
            || fields
                .iter()
                .any(|field| policy(before, field) != policy(after, field))
        {
            pending.insert(format!("Skill · {name}"));
        }
    }
    let exclusions = match id {
        HarnessId::Codex => Some((
            &before.tracked_codex_disables,
            &after.tracked_codex_disables,
        )),
        HarnessId::Antigravity => Some((
            &before.tracked_antigravity_excludes,
            &after.tracked_antigravity_excludes,
        )),
        HarnessId::Claude => None,
    };
    if let Some((previous, next)) = exclusions {
        for name in previous.symmetric_difference(next) {
            pending.insert(format!("Skill · {name}"));
        }
    }
    Ok(assigned)
}

fn overview(paths: &HostPaths) -> Result<Overview, Error> {
    let file = paths.config_dir().join("hub.toml");
    if !file.try_exists()? {
        return Ok(Overview::default());
    }
    hub_adapters::skills::guard_mounts(paths)?;
    let mut store = Store::try_open(paths)?;
    recover_store(paths, &mut store, false)?;
    let plans = Session::plans(paths, &mut store, &Default::default())?;
    let enabled = plans
        .iter()
        .map(|(session, _)| session.adapter.id())
        .collect();
    let before = &store.ledger.skills;
    let after = hub_adapters::skills::overview(paths, before, &enabled)?;
    let mut harnesses = vec![];
    for (session, plan) in plans {
        let id = session.adapter.id().name();
        // Use only managed keys and desired collision IDs. Never include
        // arbitrary live server names, native values, or warning strings.
        let mut pending: BTreeSet<_> = plan
            .patch
            .edits
            .keys()
            .cloned()
            .chain(
                session
                    .ownership
                    .drift(
                        &session.entries,
                        session.adapter.capabilities().app_mutable_subfields,
                    )
                    .into_keys(),
            )
            .chain(plan.collisions.iter().map(|c| c.source_key()))
            .collect();
        if pending.is_empty() && (plan.changed() || session.rewrite) {
            pending.insert(format!("{id} configuration"));
        }
        let assigned = assignments(session.adapter.id(), before, &after, &mut pending)?;
        harnesses.push(Harness {
            id: id.into(),
            servers: plan.patch.after.keys.keys().cloned().collect(),
            pending: pending.into_iter().collect(),
            skills: assigned,
        });
    }
    Ok(Overview {
        initialized: true,
        harnesses,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn reject_case_colliding_skill_directories() {
        let home = tempfile::tempdir().unwrap();
        let paths = HostPaths::resolve(&hub_core::HostEnv::isolated(home.path())).unwrap();
        let root = paths.config_dir().join("skills");
        for name in ["Sql-Review", "sql-review"] {
            let dir = root.join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("SKILL.md"), "").unwrap();
        }
        if fs::read_dir(&root).unwrap().count() == 2 {
            for file in ["hub.toml", "mcp.toml"] {
                fs::write(paths.config_dir().join(file), "schema_version=1").unwrap();
            }
            assert!(matches!(
                overview(&paths),
                Err(Error::Config(hub_core::config::ConfigError::Collision))
            ));
        }
    }
}
