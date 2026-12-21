use super::{runtime, Session};
use clap::{Arg, ArgAction, ArgMatches, Command};
use hub_adapters::{HarnessId, ADAPTERS};
use hub_core::{
    config::{validate_id, SecretUri},
    eject::{native, selected, Policy},
    fs::{CasFileWriter, PermissionMode},
    state::{
        applied_snapshot::PLACEHOLDER, canonical_hash, Choice, Edit, FilePatch, Journal,
        RuntimeSpec, Store,
    },
    Error, HostPaths,
};
use hub_secrets::{FileSecretStore, SecretStore};
use std::collections::BTreeMap;

pub fn confirmation() -> Arg {
    Arg::new("confirm-plaintext")
        .long("confirm-plaintext")
        .action(ArgAction::SetTrue)
        .help("Confirm writing credentials to disk despite the risk of later harness backups")
}

pub fn inherit() -> Arg {
    Arg::new("antigravity-inherit-env")
        .long("antigravity-inherit-env")
        .action(ArgAction::SetTrue)
        .help("Inherit matching STDIO variables from the Antigravity process")
}

pub fn command() -> Command {
    Command::new("eject")
        .about("Detach synced servers and restore standalone harness entries")
        .arg(Arg::new("server").required_unless_present("all").conflicts_with("all"))
        .arg(Arg::new("all").long("all").action(ArgAction::SetTrue))
        .arg(Arg::new("secrets").long("secrets").default_value("env-placeholders")
            .value_parser(["env-placeholders","omit","materialize-plaintext"])
            .help("Use native placeholders, remove servers that require secrets (omit), or write stored values after confirmation"))
        .arg(confirmation()).arg(inherit())
        .arg(Arg::new("copy-skills").long("copy-skills").action(ArgAction::SetTrue)
             .help("Detach all managed skills as local copies"))
}

pub(super) fn confirm(confirmed: bool) -> bool {
    eprintln!("Warning: plaintext credentials will be written to disk. Future harness backups (.bak and recovery files) may contain credentials. Protect the files and rotate exposed credentials.");
    if !confirmed {
        eprintln!("Cancelled. Pass --confirm-plaintext to accept this risk.");
    }
    confirmed
}

pub(super) fn environment_warning() {
    eprintln!("Warning: ${{VAR}}, env_vars, env_http_headers and inherited variables only work when VAR exists in the harness process environment. GUI launches on macOS and Windows may not load shell exports. Configure the OS user environment or launch from that terminal.");
}

pub fn run(paths: &HostPaths, args: &ArgMatches) -> Result<u8, Error> {
    let policy = match args.get_one::<String>("secrets").map(String::as_str) {
        Some("omit") => Policy::Omit,
        Some("materialize-plaintext") => Policy::Plaintext,
        _ => Policy::Environment,
    };
    let server = args.get_one::<String>("server").map(String::as_str);
    if let Some(id) = server {
        validate_id(id)?;
    }
    let confirmed = args.get_flag("confirm-plaintext");
    if policy == Policy::Plaintext {
        if !confirm(confirmed) {
            return Ok(2);
        }
    } else if confirmed {
        eprintln!("--confirm-plaintext requires --secrets materialize-plaintext.");
        return Ok(2);
    }
    detach(
        paths,
        server,
        policy,
        args.get_flag("antigravity-inherit-env"),
        args.get_flag("copy-skills"),
    )
}

pub(super) fn stored(files: &FileSecretStore<'_>, uri: &str) -> Result<String, Error> {
    Ok(runtime::text(&files.get(uri)?)?.to_owned())
}

fn detach(
    paths: &HostPaths,
    server: Option<&str>,
    policy: Policy,
    inherit: bool,
    copy: bool,
) -> Result<u8, Error> {
    hub_adapters::skills::guard_mounts(paths)?;
    let mut store = Store::open(paths)?;
    store.check_retention_sizes()?;
    super::recover_store(paths, &mut store, false)?;
    let skills = prepare_skills(paths, &store, copy)?;
    execute(
        paths,
        store,
        Options {
            server,
            policy,
            inherit,
            skills,
            dry: false,
        },
        &mut Default::default(),
    )
}

pub(super) fn prepare_skills(
    paths: &HostPaths,
    store: &Store<'_>,
    copy: bool,
) -> Result<Option<hub_core::skills::Change>, Error> {
    if !copy || store.ledger.skills.empty() {
        return Ok(None);
    }
    hub_adapters::skills::detach(paths, &store.ledger.skills).map(Some)
}

pub(super) struct Options<'a> {
    pub server: Option<&'a str>,
    pub policy: Policy,
    pub inherit: bool,
    pub skills: Option<hub_core::skills::Change>,
    pub dry: bool,
}

pub(super) fn execute(
    paths: &HostPaths,
    mut store: Store<'_>,
    options: Options<'_>,
    report: &mut hub_server::dto::Review,
) -> Result<u8, Error> {
    let Options {
        server,
        policy,
        inherit,
        skills,
        dry,
    } = options;
    let mut snapshot = store.applied_snapshot()?;
    let mut versions = Default::default();
    let mut actions = vec![];
    let mut warn = false;
    let mut manual = false;
    // Dispatch from the ledger even for a disabled harness. Do not read
    // staged mcp.toml, infer a target from a shim, or follow a moved alias.
    let targets = store.ledger.targets.clone();
    for (path, owner) in targets {
        if !hub_core::eject::targeted(&owner, server)? {
            continue;
        }
        let adapter = match owner.harness {
            Some(id) => super::adapter_for(id)?,
            None => ADAPTERS
                .iter()
                .copied()
                .find(|a| a.canonical_target_path(paths).is_ok_and(|p| p == path))
                .ok_or(Error::UnverifiedOwnership)?,
        };
        let id = adapter.id();
        if adapter.target_path(paths)? != path {
            return Err(Error::PathChanged);
        }
        let mut session = Session::open(paths, &mut store, adapter)?;
        let applied = snapshot.as_mut().ok_or(Error::InvalidState)?;
        let mut runtime = applied.runtime(id);
        let mut patch = FilePatch {
            harness: id,
            path,
            before: session.ownership.clone(),
            after: session.ownership.clone(),
            edits: BTreeMap::new(),
            codex_layout: None,
        };
        let files = FileSecretStore::under_lock(paths, store.lock());
        let mut sensitive = false;
        for (key, owner) in &patch.before.keys {
            if !selected(&patch.before, key, server)? {
                continue;
            }
            let live = session.entries.get(key).ok_or(Error::StaleTransaction)?;
            if adapter.canonical_hash(live) != owner.sha256 {
                return Err(Error::StaleTransaction);
            }
            let spec = runtime.remove(key).ok_or(Error::InvalidState)?;
            warn |= spec.has_secrets() && policy != Policy::Omit;
            manual |= spec.has_secrets()
                && policy == Policy::Environment
                && id == HarnessId::Antigravity
                && !inherit;
            let entry = native(id, live, &spec, policy, inherit, |uri| {
                sensitive = true;
                if dry {
                    Ok(PLACEHOLDER.into())
                } else {
                    stored(&files, uri)
                }
            }).inspect_err(|err|{
                if dry && matches!(err,Error::UnsupportedBinding){
                    let label=match id { HarnessId::Claude=>"Claude Code", HarnessId::Codex=>"Codex", HarnessId::Antigravity=>"Antigravity" };
                    report.notices.push(format!("{label} cannot represent these environment bindings. Choose another server or remove secret-bearing entries."));
                }
            })?;
            session.runtime_before.insert(key.clone(), spec);
            patch.after.keys.remove(key);
            patch.after.choices.retain(|_, choice| {
                !matches!(choice, Choice::Rename(alias) if alias.eq_ignore_ascii_case(key))
            });
            patch.edits.insert(
                key.clone(),
                Edit {
                    previous: Some(live.clone()),
                    new: entry,
                    secret_refs: vec![],
                },
            );
        }
        if let Some(name) = server {
            patch.after.choices.remove(&name.to_ascii_lowercase());
        } else {
            patch.after.choices.clear();
        }
        if patch.after.keys.is_empty() && patch.after.choices.is_empty() {
            patch.after.harness = None;
        }
        applied.replace_runtime(id, runtime);
        session.snapshot = Some(applied.clone());
        if patch.edits.is_empty() {
            // Exclusion cleanup owns no harness bytes, even in legacy JSONC.
            session.rewrite = false;
        } else {
            for notice in &session.notices {
                eprintln!("{notice}");
            }
        }
        adapter.check_managed(&patch)?;
        if !dry {
            session.check_version(&patch, &mut versions)?;
        }
        let mut install = Install::new(sensitive);
        if sensitive && id == HarnessId::Codex {
            let mut masked = patch.clone();
            mask_codex(&mut masked, &session.runtime_before)?;
            adapter.prepare_patch(session.raw.as_deref(), &mut masked)?;
            patch.codex_layout.clone_from(&masked.codex_layout);
            install.placeholders = Some(masked);
            install.render(&session, session.raw.as_deref(), &patch)?;
        } else if !patch.edits.is_empty() {
            adapter.prepare_patch(session.raw.as_deref(), &mut patch)?;
        }
        let mut row = super::review::summary(&session, &patch, !dry);
        if dry {
            super::review::project(&mut row, &patch, true)?;
        }
        report.harnesses.push(row);
        let mut history = patch.clone();
        let mut hashes = BTreeMap::new();
        for (key, edit) in &mut history.edits {
            if let Some(post) = edit.new.take() {
                hashes.insert(key.clone(), canonical_hash(&post, id.mutable_fields()));
            }
        }
        let mut journal = Journal::new(vec![history])?;
        journal.omitted_secrets = policy == Policy::Omit && hashes.len() < patch.edits.len();
        journal.detached = hashes;
        journal.runtime_before = std::mem::take(&mut session.runtime_before);
        session.native_install = (!patch.edits.is_empty()).then_some(install);
        actions.push((session, patch, journal.prepare()?));
    }
    if actions.is_empty() && server.is_some() {
        return Err(Error::NotSynced);
    }
    let skills = if let Some(change) = skills {
        // All version probes have finished. Check the reviewed source
        // digests before publishing any MCP or skill transaction.
        if !dry {
            hub_adapters::skills::verify_detach(paths, &change)?;
        }
        let mut journal = Journal::new(vec![])?;
        journal.skills = Some(change);
        journal.detached_skills = true;
        Some(journal.prepare()?)
    } else {
        None
    };
    if manual {
        report.notices.push("Antigravity does not expand variables. Replace <SET_IN_MCP_CONFIG> manually before use.".into());
    }
    if dry {
        return Ok(0);
    }
    if warn {
        environment_warning();
    }
    if manual {
        eprintln!("Antigravity does not expand variables. Replace <SET_IN_MCP_CONFIG> manually before use.");
    }
    for (session, _, _) in &actions {
        if session
            .native_install
            .as_ref()
            .is_some_and(|i| i.restricted)
        {
            session.preflight_plaintext()?;
        }
    }
    store.flush_changes()?;
    store.resume_prune()?;
    super::recover_preparation(paths, &mut store)?;
    for (session, patch, prepared) in actions {
        let journal = store.record_prepared(prepared)?;
        report.transactions.push(journal.tx_id.clone());
        session.commit(
            &mut store,
            &journal.tx_id,
            false,
            &patch,
            session.adapter.capabilities().reload_requirement,
        )?;
        if patch.edits.is_empty() {
            println!(
                "Cleared collision choices for {} in transaction {}.",
                patch.harness.name(),
                journal.tx_id
            );
        } else {
            println!(
                "Detached {} server(s) from {} in transaction {}.",
                patch.edits.len(),
                patch.harness.name(),
                journal.tx_id
            );
        }
    }
    if let Some(prepared) = skills {
        let journal = store.record_prepared(prepared)?;
        hub_adapters::skills::commit(paths, &mut store, &journal, false)?;
        report.transactions.push(journal.tx_id.clone());
        println!("Detached managed skills in transaction {}.", journal.tx_id);
    }
    super::prune(paths, &mut store)?;
    Ok(0)
}

// Compute Codex layout against fixed-size slots in both directions. The
// native environment forms have no literal slot and need no masking.
fn mask_codex(
    patch: &mut FilePatch,
    runtime: &BTreeMap<String, RuntimeSpec>,
) -> Result<bool, Error> {
    let mut changed = false;
    for (key, edit) in &mut patch.edits {
        let Some(native) = edit.new.as_mut() else {
            // No literal slot exists for a server removed by --secrets omit.
            continue;
        };
        let spec = runtime.get(key).ok_or(Error::InvalidState)?;
        for (field, refs) in [
            ("env", &spec.secret_env),
            ("http_headers", &spec.secret_headers),
        ] {
            for (name, uri) in refs {
                if matches!(uri, SecretUri::Secret { .. }) && native[field].get(name).is_some() {
                    native[field][name] = PLACEHOLDER.into();
                    changed = true;
                }
            }
        }
    }
    Ok(changed)
}

/// A separate path for live-only projections keeps the ordinary adapter's
/// safe-entry guard unchanged. Never pass this output to diff or journal.
pub(super) struct Install {
    restricted: bool,
    pub(super) placeholders: Option<FilePatch>,
}
impl Install {
    pub(super) fn inverse(
        patch: &FilePatch,
        runtime: &BTreeMap<String, RuntimeSpec>,
    ) -> Result<Self, Error> {
        let mut install = Self::new(false);
        if patch.harness == HarnessId::Codex {
            let mut first = patch.clone();
            first.codex_layout = None;
            for edit in first.edits.values_mut() {
                edit.new.clone_from(&edit.previous);
            }
            if mask_codex(&mut first, runtime)? {
                install.placeholders = Some(first);
            }
        }
        Ok(install)
    }

    pub(super) fn new(restricted: bool) -> Self {
        Self {
            restricted,
            placeholders: None,
        }
    }
    pub(super) fn render(
        &self,
        session: &Session,
        raw: Option<&[u8]>,
        patch: &FilePatch,
    ) -> Result<Vec<u8>, Error> {
        if let Some(first) = &self.placeholders {
            // Replay the saved Codex layout using its original placeholder
            // vocabulary. Fill only the restored slots, entirely in memory.
            let masked = session.adapter.render_patch(raw, first)?;
            let mut fill = patch.clone();
            // Undoing an eject masks the native file first, then restores
            // the managed layout. A takeover restores the layout first.
            if self.restricted {
                fill.codex_layout = None;
            }
            for (key, edit) in &mut fill.edits {
                edit.previous.clone_from(&first.edits[key].new);
            }
            return session.adapter.render_patch(Some(&masked), &fill);
        }
        session.adapter.render_patch(raw, patch)
    }
    pub(super) fn apply(&self, session: &Session, patch: &FilePatch) -> Result<(), Error> {
        session.adapter.check_managed(patch)?;
        if session.adapter.id() != patch.harness
            || session.adapter.target_path(session.paths)? != patch.path
        {
            return Err(Error::PathChanged);
        }
        let mode = if self.restricted {
            PermissionMode::EnforceRestricted
        } else {
            PermissionMode::PreserveExisting
        };
        CasFileWriter::new(mode).update_canonical(&patch.path, |raw| {
            if session.adapter.target_path(session.paths)? != patch.path {
                return Err(Error::PathChanged);
            }
            self.render(session, raw, patch)
        })
    }
}

impl Session<'_> {
    pub(super) fn preflight_plaintext(&self) -> Result<(), Error> {
        if self.adapter.target_path(self.paths)? != self.path {
            return Err(Error::PathChanged);
        }
        CasFileWriter::preflight_plaintext(&self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        fs::cas_writer::BEFORE_RESTRICTED_WRITE,
        permissions::{assert_private_file, assert_private_handle},
        state::{AppliedSnapshot, Owner, RuntimeSpec},
        HostEnv,
    };
    use hub_secrets::SecretValue;
    use serde_json::json;
    use std::fs;

    #[test]
    fn both_plaintext_commands_gate_the_first_byte_on_private_handles() {
        for rollback in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o700)).unwrap();
            }
            let paths = HostPaths::resolve(&HostEnv::isolated(tmp.path())).unwrap();
            super::super::init::run(&paths).unwrap();
            let id = HarnessId::Claude;
            let adapter = super::super::adapter_for(id).unwrap();
            let path = adapter.target_path(&paths).unwrap();
            let value = format!("fixture-{}", std::process::id());
            if rollback {
                let raw = json!({"mcpServers":{"demo":{"command":"old","env":{"FIRST":value}}}});
                CasFileWriter::default()
                    .update(&path, |_| Ok(raw.to_string().into_bytes()))
                    .unwrap();
                fs::write(
                    paths.config_dir().join("mcp.toml"),
                    "schema_version=1\n[servers.demo]\ncommand='new'",
                )
                .unwrap();
                super::super::sync::run(&paths, false, vec!["demo=takeover".into()]).unwrap();
            } else {
                // The unit-test executable has a hashed name. Bind the same
                // launcher shape the installed agenthub executable emits.
                let mut entry =
                    json!({"command":"runner","secret_env":{"FIRST":"secret://demo/one"}});
                let spec = RuntimeSpec::from_entry(&entry).unwrap();
                hub_adapters::bind_helpers(
                    adapter,
                    &paths,
                    &path.with_file_name("agenthub"),
                    "demo",
                    &mut entry,
                )
                .unwrap();
                let raw = json!({"mcpServers":{"demo":entry}});
                CasFileWriter::default()
                    .update(&path, |_| Ok(raw.to_string().into_bytes()))
                    .unwrap();
                let mut store = Store::open(&paths).unwrap();
                let owner = store.ledger.targets.entry(path.clone()).or_default();
                owner.harness = Some(id);
                owner.keys.insert(
                    "demo".into(),
                    Owner {
                        alias_source: None,
                        sha256: adapter.canonical_hash(&entry),
                        last_tx: "prior".into(),
                    },
                );
                let mut snapshot = AppliedSnapshot::empty(&paths);
                snapshot.replace_runtime(id, BTreeMap::from([("demo".into(), spec)]));
                snapshot.save(&paths, store.lock()).unwrap();
                FileSecretStore::under_lock(&paths, store.lock())
                    .set(
                        "secret://demo/one",
                        SecretValue::new(value.as_bytes()).unwrap(),
                    )
                    .unwrap();
                store.save().unwrap();
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            }
            #[cfg(windows)]
            {
                let bytes = fs::read(&path).unwrap();
                fs::remove_file(&path).unwrap();
                hub_core::permissions::inherited_fixture(&path).unwrap();
                fs::write(&path, bytes).unwrap();
            }
            assert!(assert_private_file(&path).is_err());
            BEFORE_RESTRICTED_WRITE.set(Some(|target, temp| {
                assert_eq!(temp.metadata().unwrap().len(), 0);
                assert_private_handle(target).unwrap();
                assert_private_handle(temp).unwrap();
            }));
            let execute = |confirmed: bool| {
                let mut args = vec!["--secrets", "materialize-plaintext"];
                if confirmed {
                    args.push("--confirm-plaintext");
                }
                if rollback {
                    let cli = Command::new("rollback")
                        .no_binary_name(true)
                        .arg(Arg::new("tx").long("tx"))
                        .arg(Arg::new("secrets").long("secrets"))
                        .arg(confirmation())
                        .arg(inherit())
                        .get_matches_from(args);
                    super::super::rollback::command(&paths, &cli)
                } else {
                    args.push("--all");
                    run(
                        &paths,
                        &command().no_binary_name(true).get_matches_from(args),
                    )
                }
            };
            assert_eq!(execute(false).unwrap(), 2);
            assert!(BEFORE_RESTRICTED_WRITE.get().is_some());
            let other = path.with_file_name("alias");
            fs::hard_link(&path, &other).unwrap();
            assert!(execute(true).is_err());
            assert!(BEFORE_RESTRICTED_WRITE.get().is_some());
            fs::remove_file(other).unwrap();
            assert_eq!(execute(true).unwrap(), 0);
            assert!(BEFORE_RESTRICTED_WRITE.get().is_none());
            assert_private_file(&path).unwrap();
            assert!(fs::read_to_string(&path).unwrap().contains(&value));
        }
    }
}
