use clap::{Arg, ArgMatches, Command};
use hub_core::{
    config::validate_id,
    fs::ProcessLock,
    state::{AppliedSnapshot, HarnessId},
    Error, HostPaths,
};
use hub_secrets::{EnvSecretStore, FileSecretStore, SecretStore, SecretUri, SecretValue};
use std::collections::BTreeMap;

pub(super) type Values = BTreeMap<String, SecretValue>;

pub fn command(name: &'static str) -> Command {
    let command = Command::new(name)
        .about(if name == "run-mcp" {
            "Launch an applied STDIO server"
        } else {
            "Print applied dynamic HTTP headers"
        })
        .arg(Arg::new("id").required(true).allow_hyphen_values(true))
        .arg(
            Arg::new("harness")
                .long("harness")
                .value_parser(["claude", "codex", "antigravity"]),
        );
    if name == "mcp-headers" {
        command.arg(Arg::new("binding").long("binding").requires("harness"))
    } else {
        command.after_help(
            "Windows requires a native executable. The launcher does not run .cmd or .bat wrappers through a shell. For JavaScript, set command to a trusted node.exe and pass the script path as a separate argument in args.",
        )
    }
}

pub fn run(paths: &HostPaths, name: &str, args: &ArgMatches) -> Result<u8, Error> {
    let id = args.get_one::<String>("id").ok_or(Error::InvalidServer)?;
    validate_id(id)?;
    paths.check_launch_dir()?;
    let lock = ProcessLock::lock(paths)?;
    let mut snapshot = AppliedSnapshot::load_for_launch(paths, &lock)?;
    let harness = match args.get_one::<String>("harness").map(String::as_str) {
        Some("claude") => Some(HarnessId::Claude),
        Some("codex") => Some(HarnessId::Codex),
        Some("antigravity") => Some(HarnessId::Antigravity),
        _ => None,
    };
    let spec = match harness {
        Some(h) => snapshot
            .harnesses
            .get_mut(&h)
            .and_then(|servers| servers.remove(id)),
        None => snapshot.servers.remove(id),
    }
    .ok_or(Error::InvalidServer)?;
    if name == "mcp-headers" {
        if let Some(expected) = args.get_one::<String>("binding") {
            let actual = hub_core::state::helper::binding(
                harness.ok_or(Error::InvalidServer)?,
                id,
                spec.url.as_deref().ok_or(Error::InvalidServer)?,
            )?;
            if actual != *expected {
                return Err(Error::InvalidServer);
            }
        }
    }
    let bindings = match name {
        "run-mcp" if spec.command.is_some() => &spec.secret_env,
        "mcp-headers" if spec.url.is_some() => &spec.secret_headers,
        _ => return Err(Error::InvalidServer),
    };
    let files = FileSecretStore::under_lock(paths, &lock);
    let env = EnvSecretStore::default();
    let mut values = Values::new();
    for (key, uri) in bindings {
        let value = match uri {
            SecretUri::Secret { server, key } => files.get(&format!("secret://{server}/{key}"))?,
            SecretUri::Env(var) => env.get(&format!("env://{var}"))?,
        };
        values.insert(key.clone(), value);
    }
    // Never hold the transaction lock for the lifetime of the server.
    drop(lock);
    if name == "run-mcp" {
        super::run_mcp::launch(spec, values)
    } else {
        super::mcp_headers::emit(values)
    }
}

pub(super) fn text(value: &SecretValue) -> Result<&str, Error> {
    std::str::from_utf8(value.expose())
        .ok()
        .filter(|s| !s.contains('\0'))
        .ok_or(Error::InvalidSecretStore)
}
