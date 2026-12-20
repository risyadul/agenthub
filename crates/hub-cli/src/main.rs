mod commands;
use clap::{Arg, ArgAction, Command};
use hub_core::{Error, HostEnv, HostPaths};
use std::{path::PathBuf, process::ExitCode};

const PROFILE_SCOPE: &str = "Codex profile checks inspect configuration files only. Launch-time overrides are unavailable without launch context.";

fn run() -> Result<u8, Error> {
    let command = Command::new("agenthub")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Manage local agent harness configuration")
        .arg_required_else_help(true)
        .subcommand_required(true)
        .arg(
            Arg::new("data-dir")
                .long("data-dir")
                .global(true)
                .value_parser(clap::value_parser!(PathBuf))
                .help("Absolute path to private runtime data"),
        )
        .subcommand(
            Command::new("adopt")
                .about("Import existing MCP servers and skills by exact name")
                .arg(
                    Arg::new("dry-run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Preview without creating files or acquiring a lock"),
                ),
        )
        .subcommand(
            Command::new("init")
                .about("Create missing configuration files and private runtime storage"),
        )
        .subcommand(
            Command::new("doctor")
                .about("Check skills, commands, secrets and legacy backups without changing files")
                .after_help(PROFILE_SCOPE)
                .arg(Arg::new("json").long("json").action(ArgAction::SetTrue)),
        )
        .subcommand(
            Command::new("status")
                .about("Report drift and preview pending changes")
                .after_help(PROFILE_SCOPE)
                .arg(Arg::new("json").long("json").action(ArgAction::SetTrue)),
        )
        .subcommand(
            Command::new("sync")
                .about("Reconcile managed MCP servers and skills")
                .after_help(PROFILE_SCOPE)
                .arg(
                    Arg::new("dry-run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Preview changes and exit 2 if any are pending"),
                )
                .arg(
                    Arg::new("collision")
                        .long("collision")
                        .action(ArgAction::Append)
                        .value_name("SERVER=takeover|rename:ALIAS|exclude")
                        .help("Resolve a first-sync collision. May be repeated"),
                ),
        )
        .subcommand(commands::eject::command())
        .subcommand(
            Command::new("rollback")
                .arg(
                    Arg::new("secrets")
                        .long("secrets")
                        .value_parser(["env-placeholders", "materialize-plaintext"])
                        .conflicts_with_all(["recover", "prune"])
                        .help("Restore takeover placeholders by default or explicitly re-materialize stored credentials"),
                )
                .arg(commands::eject::confirmation().requires("secrets"))
                .arg(commands::eject::inherit().requires("secrets"))
                .about("Undo the latest or a specified transaction")
                .arg(Arg::new("tx").long("tx").value_name("ID"))
                .arg(
                    Arg::new("recover")
                        .long("recover")
                        .requires("tx")
                        .value_parser(["applied", "aborted"])
                        .help("Confirm an MCP install or resume (applied) or compensate (aborted) an interrupted skill transaction"),
                )
                .arg(
                    Arg::new("prune")
                        .long("prune")
                        .action(ArgAction::SetTrue)
                        .conflicts_with("tx")
                        .help("Prune old journals without rolling back"),
                ),
        )
        .subcommand(commands::runtime::command("run-mcp"))
        .subcommand(commands::runtime::command("mcp-headers"))
        .subcommand(commands::ui::command())
        .subcommand(commands::secret::command());
    let cli = match command.try_get_matches() {
        Ok(cli) => cli,
        // clap normally quotes rejected input. A mistakenly supplied value
        // must never be copied to stderr, including an unknown flag.
        Err(error) if error.use_stderr() && std::env::args_os().any(|arg| arg == "secret") => {
            eprintln!("Invalid secret command. See agenthub secret --help. Supply values only through stdin.");
            return Ok(2);
        }
        Err(error)
            if error.use_stderr()
                && std::env::args_os().any(|arg| arg == "run-mcp" || arg == "mcp-headers") =>
        {
            eprintln!("Invalid MCP helper command. See agenthub run-mcp --help or agenthub mcp-headers --help.");
            return Ok(2);
        }
        Err(error) if error.use_stderr() && std::env::args_os().any(|arg| arg == "doctor") => {
            eprintln!("Invalid doctor command. See agenthub doctor --help.");
            return Ok(2);
        }
        Err(error) => error.exit(),
    };
    let env = HostEnv::from_process();
    if let Some((name @ ("run-mcp" | "mcp-headers"), args)) = cli.subcommand() {
        let dir = cli
            .get_one::<PathBuf>("data-dir")
            .ok_or(Error::InvalidDataDir)?;
        let paths = HostPaths::with_data_dir(&env, dir)?;
        return commands::runtime::run(&paths, name, args);
    }
    let paths = match cli.get_one::<PathBuf>("data-dir") {
        Some(dir) => HostPaths::with_data_dir(&env, dir),
        None => HostPaths::resolve(&env),
    };
    if let Some(("doctor", args)) = cli.subcommand() {
        return Ok(commands::doctor::run(
            paths.as_ref().ok(),
            args.get_flag("json"),
        ));
    }
    let paths = paths?;
    match cli.subcommand() {
        Some(("ui", args)) => commands::ui::run(paths, args),
        Some(("secret", args)) => commands::secret::run(&paths, args),
        Some(("adopt", args)) => commands::adopt::run(&paths, args.get_flag("dry-run")),
        Some(("init", _)) => commands::init::run(&paths),
        Some(("status", args)) => commands::status::run(&paths, args.get_flag("json")),
        Some(("sync", args)) => commands::sync::run(
            &paths,
            args.get_flag("dry-run"),
            args.get_many::<String>("collision")
                .into_iter()
                .flatten()
                .cloned()
                .collect(),
        ),
        Some(("eject", args)) => commands::eject::run(&paths, args),
        Some(("rollback", args)) => commands::rollback::command(&paths, args),
        _ => unreachable!(),
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("agenthub: {error}");
            ExitCode::FAILURE
        }
    }
}
