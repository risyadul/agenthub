use clap::{Arg, ArgMatches, Command};
use hub_core::{Error, HostPaths};
use hub_secrets::{FileSecretStore, SecretStore, SecretUri, SecretValue};
use std::io::{self, IsTerminal, Read};

pub fn command() -> Command {
    let key = || Arg::new("key").value_name("SERVER/KEY").required(true);
    Command::new("secret")
        .about("Manage private local credentials")
        .subcommand_required(true)
        .subcommand(
            Command::new("set")
                .arg(key())
                .about("Read a credential from piped stdin"),
        )
        .subcommand(Command::new("list").about("List stored references only"))
        .subcommand(
            Command::new("delete")
                .arg(key())
                .about("Delete a credential"),
        )
}

fn stdin_value() -> Result<SecretValue, Error> {
    let mut input = io::stdin().lock();
    if input.is_terminal() {
        return Err(
            io::Error::other("pipe the secret through stdin to avoid terminal echo").into(),
        );
    }
    let mut bytes = Vec::new();
    input.read_to_end(&mut bytes)?;
    // Drop one line terminator, preserving whitespace and embedded newlines.
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    }
    SecretValue::new(bytes)
}

pub fn run(paths: &HostPaths, args: &ArgMatches) -> Result<u8, Error> {
    hub_adapters::skills::guard_mounts(paths)?;
    let (action, args) = args.subcommand().ok_or(Error::InvalidSecretStore)?;
    if action == "list" {
        for uri in FileSecretStore::open(paths)?.list()? {
            println!("{uri}");
        }
        return Ok(0);
    }
    let key = args
        .get_one::<String>("key")
        .ok_or(Error::InvalidSecretStore)?;
    let uri = format!("secret://{key}");
    // The CLI can only change active keys. Backup keys belong to retention.
    uri.parse::<SecretUri>()?;
    if action == "set" {
        // Do not hold process.lock while waiting on a pipe.
        let value = stdin_value()?;
        FileSecretStore::open(paths)?.set(&uri, value)?;
    } else {
        FileSecretStore::open(paths)?.delete(&uri)?;
    }
    println!("{uri}");
    Ok(0)
}
