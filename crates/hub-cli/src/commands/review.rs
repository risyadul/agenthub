//! Shared dashboard transaction entry point. Keep one lock from the first
//! read through the last commit. Previews never probe binaries or write files.
use super::*;
use hub_core::{config::validate_id, planner::DisplayNames, redact};
use hub_server::dto::{Changes, Operation, Review, Transaction};

pub(super) type Choices = BTreeMap<HarnessId, BTreeMap<String, Resolution>>;

pub(super) fn summary(session: &Session<'_>, patch: &FilePatch, applied: bool) -> Changes {
    let id = patch.harness;
    let (file, restart) = match id {
        HarnessId::Claude => (".claude.json", "Restart the session or reconnect via /mcp."),
        HarnessId::Codex => ("config.toml", "Restart Codex CLI or Desktop."),
        HarnessId::Antigravity => ("mcp_config.json", "Click Restart in the /mcp panel."),
    };
    Changes {
        id: id.name().into(),
        file: file.into(),
        diff: String::new(),
        native: String::new(),
        changed: session.rewrite || !patch.edits.is_empty() || patch.before != patch.after,
        collisions: Vec::new(),
        notices: session
            .notices
            .iter()
            .map(|s| {
                // Keep known reason codes outside the opaque-value filter.
                if let Some((name, _)) = s.split_once(" SKIPPED_NO_HEADERS_HELPER ") {
                    format!(
                        "{} SKIPPED_NO_HEADERS_HELPER — Antigravity cannot supply secret headers.",
                        redact::text(name)
                    )
                } else {
                    redact::text(s.strip_prefix(&format!("{} ", id.name())).unwrap_or(s))
                }
            })
            .collect(),
        restart: (applied && (session.rewrite || !patch.edits.is_empty())).then(|| restart.into()),
    }
}

// Only changed entries are projected. Unrelated native configuration never
// enters the response. Redact structured values before serialization.
pub(super) fn project(row: &mut Changes, patch: &FilePatch, native: bool) -> Result<(), Error> {
    let names = DisplayNames::new(&Entries::new(), patch, &[]);
    let render = |next: bool| -> Result<String, Error> {
        let entries = patch
            .edits
            .iter()
            .filter_map(|(key, edit)| {
                let value = if next { &edit.new } else { &edit.previous };
                Some((key.clone(), value.clone()?))
            })
            .collect();
        let safe = names.preview(&entries);
        if patch.harness == HarnessId::Codex {
            hub_adapters::codex::preview_toml(&safe)
        } else {
            Ok(format!("{safe:#}\n"))
        }
    };
    let after = render(true)?;
    row.diff = DisplayNames::unified(&render(false)?, &after, &row.file);
    if native {
        row.native = after;
    }
    Ok(())
}

fn history(paths: &HostPaths, store: &mut Store<'_>, report: &mut Review) -> Result<(), Error> {
    for id in store.ledger.active.clone().into_iter().rev() {
        let candidate = store.rollback_candidate(&id).and_then(|journal| {
            rollback::eligible(paths, store, &journal)?;
            Ok(journal)
        });
        let journal = match candidate {
            Ok(journal) => journal,
            Err(Error::UnsafeJournal) => {
                report.notices.push("An older transaction cannot be safely restored and was left out of rollback history.".into());
                continue;
            }
            Err(
                Error::StaleTransaction
                | Error::SkillConflict
                | Error::InvalidSkill
                | Error::PathChanged
                | Error::InvalidCollision
                | Error::UnsupportedTargetShape,
            ) => continue,
            Err(error) => return Err(error),
        };
        let file = journal.files.first();
        report.rollback.push(Transaction {
            id: id.clone(),
            target: file.map_or("skills", |f| f.harness.name()).into(),
            plaintext_available: file
                .is_some_and(|f| f.edits.values().any(|edit| !edit.secret_refs.is_empty())),
        });
    }
    Ok(())
}

fn label(report: &mut Review, name: &str) -> String {
    if redact::text(name) == name {
        return name.into();
    }
    let handle = revision::handle(&name.to_ascii_lowercase());
    let label = format!("{} #{}", redact::MASK, &handle[1..11]);
    report.handles.insert(label.clone(), handle);
    label
}

fn inventory(store: &Store<'_>, report: &mut Review) -> Result<BTreeMap<String, String>, Error> {
    let snapshot = store.applied_snapshot()?;
    let mut names = BTreeMap::new();
    for owner in store.ledger.targets.values() {
        if owner.keys.is_empty() {
            continue;
        }
        let id = owner.harness.ok_or(Error::UnverifiedOwnership)?;
        let runtime = snapshot.as_ref().ok_or(Error::InvalidState)?.runtime(id);
        for key in owner.keys.keys() {
            if !runtime.contains_key(key) {
                return Err(Error::InvalidState);
            }
            let name = match owner.logical_name(key) {
                Ok(name) => name,
                Err(Error::UnverifiedOwnership) => {
                    report.unverified_aliases = true;
                    key
                }
                Err(err) => return Err(err),
            };
            validate_id(name)?;
            let display = label(report, name);
            names.insert(
                report.handles.get(&display).cloned().unwrap_or(display),
                name.to_owned(),
            );
        }
    }
    report.managed_skills = !store.ledger.skills.empty();
    if report.unverified_aliases {
        // The all-server projection needs no logical-name inference.
        // Never accept a native display label as a scoped selector.
        report.notices.push("Sync to verify older aliases before ejecting a single server. You can still eject all synced servers.".into());
        return Ok(BTreeMap::new());
    }
    report.servers = names.values().map(|name| label(report, name)).collect();
    Ok(names)
}

pub(super) fn dashboard(paths: &HostPaths, operation: Operation) -> Result<Review, Error> {
    let paths = &paths.for_dashboard();
    let dry = matches!(
        operation,
        Operation::Sync { dry: true, .. } | Operation::Eject { dry: true, .. }
    );
    paths.check_config_dir()?;
    hub_core::skills::direct(&paths.config_dir().join("hub.toml"))?;
    if matches!(operation, Operation::Sync { .. }) {
        hub_core::skills::direct(&paths.config_dir().join("mcp.toml"))?;
    }
    hub_adapters::skills::guard_mounts(paths)?;
    let mut store = if dry {
        Store::try_preview(paths)?
    } else {
        Some(Store::try_open(paths)?)
    };
    if let Some(store) = store.as_mut() {
        store.check_retention_sizes()?;
        recover_store(
            paths,
            store,
            matches!(operation, Operation::Rollback { .. }),
        )?;
    }
    let mut report = Review::default();
    match operation {
        Operation::Rollback { tx, plaintext } => {
            if rollback::restore(
                paths,
                store.ok_or(Error::InvalidState)?,
                tx,
                plaintext.then_some(false),
                &mut report,
            )? != 0
            {
                return Err(Error::InvalidState);
            }
        }
        Operation::Eject {
            dry,
            revision,
            server,
            policy,
            copy,
        } => {
            if let Some(store) = store {
                let mut version = revision::Version::new(paths, Some(&store), false)?;
                version.add(server.as_deref().unwrap_or("").as_bytes());
                version.add(&[copy as u8, policy as u8]);
                let names = inventory(&store, &mut report)?;
                let server = server
                    .map(|id| {
                        names.get(&id).cloned().ok_or(if dry {
                            Error::NotSynced
                        } else {
                            Error::ConcurrentWrite
                        })
                    })
                    .transpose()?;
                // Keep the complete ledger and applied snapshot in the
                // revision, but only bind live files in the selected scope.
                let skills = eject::prepare_skills(paths, &store, copy)?;
                version.eject(paths, &store, server.as_deref(), skills.as_ref(), policy)?;
                report.revision = version.finish(revision, dry)?;
                let result = eject::execute(
                    paths,
                    store,
                    eject::Options {
                        server: server.as_deref(),
                        policy,
                        skills,
                        // Matching env:// keys must remain inherited on
                        // Antigravity. Never read the dashboard environment.
                        inherit: policy == hub_core::eject::Policy::Plaintext,
                        dry,
                    },
                    &mut report,
                );
                // A binding that cannot be expressed in one target must
                // not prevent choosing a different scope or the omit policy.
                if dry && matches!(result, Err(Error::UnsupportedBinding)) {
                    report.harnesses.clear();
                    report.blocked = true;
                } else {
                    result?;
                }
            } else if server.is_some() {
                return Err(Error::NotSynced);
            }
        }
        Operation::Sync {
            dry,
            decisions,
            revision,
        } => {
            let mut version = revision::Version::new(paths, store.as_ref(), true)?;
            version.add(&serde_json::to_vec(&decisions).map_err(|_| Error::InvalidCollision)?);
            let mut choices = Choices::new();
            for d in decisions {
                if !d.server.starts_with('@') {
                    validate_id(&d.server)?;
                }
                if choices
                    .entry(d.harness)
                    .or_default()
                    .insert(d.server.to_ascii_lowercase(), d.resolution.parse()?)
                    .is_some()
                {
                    return Err(Error::InvalidCollision);
                }
            }
            if dry {
                if let Some(s) = store.as_mut() {
                    history(paths, s, &mut report)?;
                }
            }
            if dry && !paths.config_dir().join("hub.toml").try_exists()? {
                return Ok(report);
            }
            let plans = Session::scoped_plans(paths, store.as_mut(), &BTreeMap::new(), &choices)?;
            for (session, plan) in &plans {
                let mut row = summary(session, &plan.patch, !dry);
                version.add(session.raw.as_deref().unwrap_or_default());
                version.add(&serde_json::to_vec(&plan.patch).map_err(|_| Error::InvalidState)?);
                version
                    .add(&serde_json::to_vec(&session.snapshot).map_err(|_| Error::InvalidState)?);
                let names = DisplayNames::new(&session.entries, &plan.patch, &plan.collisions);
                for collision in &plan.collisions {
                    let display = names.collision(collision).source;
                    let source = if display.starts_with(redact::MASK) {
                        let handle = revision::handle(&collision.source_key());
                        let label = format!("{} #{}", redact::MASK, &handle[1..11]);
                        report.handles.insert(label.clone(), handle);
                        label
                    } else {
                        display.to_owned()
                    };
                    if !row.collisions.contains(&source) {
                        row.collisions.push(source)
                    }
                }
                if dry {
                    // Reject unsafe takeover inverses before offering Apply.
                    if !session.selected.is_empty() && plan.collisions.is_empty() {
                        let mut journal = hub_core::state::Journal::new(vec![plan.patch.clone()])?;
                        sync::prepare_takeover(
                            &mut journal,
                            &mut plan.patch.clone(),
                            &session.selected,
                        )?;
                    }
                    project(&mut row, &plan.patch, false)?;
                }
                report.harnesses.push(row);
            }
            let enabled = plans.iter().map(|(s, _)| s.adapter.id()).collect();
            let empty = Default::default();
            let skills = match hub_adapters::skills::plan(
                paths,
                store.as_ref().map_or(&empty, |s| &s.ledger.skills),
                &enabled,
            ) {
                Ok(plan) => plan,
                Err(Error::SkillConflict | Error::InvalidSkill) => {
                    if !dry {
                        return Err(Error::ConcurrentWrite);
                    }
                    report.blocked = true;
                    report.notices.push("Sync blocked by a standalone or changed skill. Keep the directory intact and use rollback to restore a managed copy.".into());
                    return Ok(report);
                }
                Err(err) => return Err(err),
            };
            version.skills(&skills.after)?;
            report.revision = version.finish(revision, dry)?;
            if dry {
                report.skills = skills.diff.iter().map(|s| redact::text(s)).collect();
                report
                    .notices
                    .extend(skills.notices.iter().map(|s| redact::text(s)));
            } else if sync::execute(
                paths,
                store.ok_or(Error::InvalidState)?,
                plans,
                skills,
                false,
                &mut report,
            )? != 0
            {
                return Err(Error::InvalidCollision);
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{eject::Policy, fs::ProcessLock, HostEnv};
    use hub_server::dto::Decision;

    fn fixture() -> (tempfile::TempDir, HostPaths) {
        let home = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
        }
        let paths = HostPaths::resolve(&HostEnv::isolated(home.path())).unwrap();
        paths.create_config_dir().unwrap();
        fs::write(paths.config_dir().join("hub.toml"), "schema_version=1").unwrap();
        fs::write(
            paths.config_dir().join("mcp.toml"),
            "schema_version=1\n[servers.docs]\ncommand='docs'",
        )
        .unwrap();
        (home, paths)
    }

    fn sync(dry: bool, choice: Option<&str>) -> Operation {
        Operation::Sync {
            dry,
            revision: None,
            decisions: choice
                .into_iter()
                .map(|resolution| Decision {
                    harness: HarnessId::Claude,
                    server: "docs".into(),
                    resolution: resolution.into(),
                })
                .collect(),
        }
    }
    fn eject(dry: bool) -> Operation {
        Operation::Eject {
            revision: None,
            server: None,
            policy: Policy::Environment,
            copy: false,
            dry,
        }
    }

    #[test]
    fn previews_create_nothing_and_transactions_never_wait() {
        let (_home, paths) = fixture();
        assert!(dashboard(&paths, sync(true, None)).unwrap().harnesses[0]
            .diff
            .contains("docs"));
        assert!(dashboard(&paths, eject(true)).unwrap().servers.is_empty());
        assert!(!paths.data_dir().join("process.lock").exists());
        let _held = ProcessLock::lock(&paths).unwrap();
        for op in [
            sync(true, None),
            sync(false, None),
            eject(true),
            eject(false),
            Operation::Rollback {
                tx: None,
                plaintext: false,
            },
        ] {
            assert!(matches!(dashboard(&paths, op), Err(Error::LockBusy)));
        }
    }

    #[cfg(unix)]
    #[test]
    fn sync_refuses_redirected_config_before_creating_a_lock() {
        let (home, paths) = fixture();
        let mcp = paths.config_dir().join("mcp.toml");
        let outside = home.path().join("outside");
        fs::rename(&mcp, &outside).unwrap();
        std::os::unix::fs::symlink(outside, mcp).unwrap();
        for dry in [true, false] {
            assert!(dashboard(&paths, sync(dry, None)).is_err());
        }
        assert!(!paths.data_dir().join("process.lock").exists());
        assert!(!home.path().join(".claude.json").exists());
    }

    #[test]
    fn scoped_collisions_and_placeholder_inverse() {
        for choice in ["exclude", "rename:guide", "takeover"] {
            let (home, paths) = fixture();
            let target = home.path().join(".claude.json");
            let secret = format!("private-{}", std::process::id());
            let raw =
                serde_json::json!({"mcpServers":{"docs":{"command":"old","env":{"INPUT":secret}}}})
                    .to_string();
            fs::write(&target, &raw).unwrap();
            let preview = dashboard(&paths, sync(true, None)).unwrap();
            assert_eq!(preview.harnesses[0].collisions, ["docs"]);
            let preview = dashboard(&paths, sync(true, Some(choice))).unwrap();
            assert!(fs::read_to_string(&target).unwrap() == raw);
            assert!(!paths.data_dir().join("process.lock").exists());
            let diff = &preview.harnesses[0].diff;
            assert!(!diff.contains("//") && !diff.contains(&secret));
            if choice == "takeover" {
                assert!(diff.contains(redact::MASK));
            }
            let mut op = sync(false, Some(choice));
            if let Operation::Sync { revision, .. } = &mut op {
                *revision = Some(preview.revision.clone());
            }
            let result = dashboard(&paths, op).unwrap();
            assert_eq!(result.transactions.len(), 1);
            assert_eq!(result.harnesses[0].restart.is_some(), choice != "exclude");
            let review = dashboard(&paths, sync(true, None)).unwrap();
            assert_eq!(review.rollback[0].plaintext_available, choice == "takeover");
            if choice == "takeover" {
                assert!(!fs::read_to_string(&target).unwrap().contains(&secret));
                let journal = paths
                    .data_dir()
                    .join(format!("backups/{}.journal.json", result.transactions[0]));
                assert!(!fs::read_to_string(journal).unwrap().contains(&secret));
                dashboard(
                    &paths,
                    Operation::Rollback {
                        tx: None,
                        plaintext: false,
                    },
                )
                .unwrap();
                assert!(fs::read_to_string(&target)
                    .unwrap()
                    .contains("<SET_IN_MCP_CONFIG>"));
            } else {
                let preview = dashboard(&paths, eject(true)).unwrap();
                assert_eq!(preview.servers.len(), usize::from(choice != "exclude"));
            }
        }
    }
}
