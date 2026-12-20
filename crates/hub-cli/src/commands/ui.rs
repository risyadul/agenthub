use super::{recover_store, Session, Store};
use clap::{Arg, ArgAction, ArgMatches, Command};
use hub_core::{
    config::{effective_name, validate_id, Config, Kind},
    Error, HostPaths,
};
use hub_server::{
    dto::{Harness, Overview},
    Options,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    time::Duration,
};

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
    hub_server::run(paths, Options { browser, idle }, overview)?;
    Ok(0)
}

fn skills(paths: &HostPaths, hub: &Config, id: &str) -> Result<Vec<String>, Error> {
    let root = paths.config_dir().join("skills");
    let mut names = BTreeMap::new();
    if root.is_dir() && !root.is_symlink() {
        for dir in fs::read_dir(root)? {
            let dir = dir?;
            if dir.file_type()?.is_dir() && dir.path().join("SKILL.md").is_file() {
                if let Ok(name) = dir.file_name().into_string() {
                    if validate_id(&name).is_ok()
                        && names.insert(name.to_ascii_lowercase(), name).is_some()
                    {
                        return Err(hub_core::config::ConfigError::Collision.into());
                    }
                }
            }
        }
    }
    let doc = hub.document();
    if let Some(table) = doc.get("skills").and_then(|s| s.as_table_like()) {
        for (name, policy) in table
            .iter()
            .filter(|(name, _)| !matches!(*name, "overrides" | "external_sources"))
            .chain(
                table
                    .get("overrides")
                    .and_then(|s| s.as_table_like())
                    .into_iter()
                    .flat_map(|t| t.iter()),
            )
        {
            if effective_name(
                policy.as_table_like().ok_or(Error::InvalidServer)?,
                name,
                id,
                doc,
            )?
            .is_some()
            {
                names
                    .entry(name.to_ascii_lowercase())
                    .or_insert_with(|| name.to_owned());
            } else {
                names.remove(&name.to_ascii_lowercase());
            }
        }
    }
    Ok(names.into_values().collect())
}

fn overview(paths: &HostPaths) -> Result<Overview, Error> {
    let file = paths.config_dir().join("hub.toml");
    if !file.try_exists()? {
        return Ok(Overview::default());
    }
    hub_adapters::skills::guard_mounts(paths)?;
    let mut store = Store::try_open(paths)?;
    recover_store(paths, &mut store, false)?;
    let hub = Config::parse(Kind::Hub, &fs::read_to_string(file)?)?;
    let mut harnesses = vec![];
    for (session, plan) in Session::plans(paths, &mut store, &Default::default())? {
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
        harnesses.push(Harness {
            id: id.into(),
            servers: plan.patch.after.keys.keys().cloned().collect(),
            pending: pending.into_iter().collect(),
            skills: skills(paths, &hub, id)?,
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
            let hub = Config::parse(Kind::Hub, "schema_version=1").unwrap();
            assert!(matches!(
                skills(&paths, &hub, "codex"),
                Err(Error::Config(hub_core::config::ConfigError::Collision))
            ));
        }
    }
}
