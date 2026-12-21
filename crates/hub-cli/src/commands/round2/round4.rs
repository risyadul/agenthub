use super::*;

fn interrupted_policy() -> Case {
    let c = Case::new();
    c.config("enabled_harnesses=['codex']\n[skills.a]\nmanual_only=true");
    skills::INTERRUPT_AFTER.set(Some(1));
    assert!(sync::run(&c.paths, false, vec![]).is_err());
    assert!(c.src.join("agents/openai.yaml").is_file());
    c
}

fn replaced_parent(applied: bool) {
    let c = interrupted_policy();
    let parent = c.src.join("agents");
    let moved = c.src.join("original");
    let ledger = c.paths.data_dir().join("state.json");
    let evidence = fs::read(&ledger).unwrap();
    let original = fs::read(parent.join("openai.yaml")).unwrap();
    fs::rename(&parent, &moved).unwrap();
    fs::create_dir(&parent).unwrap();
    let file = parent.join("openai.yaml");
    fs::write(&file, &original).unwrap();
    let replacement = skills::artifact::identity(&parent).unwrap();
    let stamp = file.metadata().unwrap().modified().unwrap();
    let recovery = c.recover(applied);
    assert_eq!(fs::read(&file).unwrap(), original);
    assert_eq!(file.metadata().unwrap().modified().unwrap(), stamp);
    assert_eq!(skills::artifact::identity(&parent).unwrap(), replacement);
    assert_eq!(fs::read(moved.join("openai.yaml")).unwrap(), original);
    assert!(recovery.is_err());
    assert_eq!(fs::read(&ledger).unwrap(), evidence);
    fs::rename(&parent, c.src.join("independent")).unwrap();
    fs::rename(moved, parent).unwrap();
    c.recover(applied).unwrap();
    assert!(Store::open(&c.paths)
        .unwrap()
        .ledger
        .pending_skills
        .is_none());
}
#[test]
fn r4_block_011_replacement_apply() {
    replaced_parent(true)
}
#[test]
fn r4_block_011_replacement_abort() {
    replaced_parent(false)
}
#[test]
fn r4_block_011_preserve_unrelated_child() {
    let c = interrupted_policy();
    let parent = c.src.join("agents");
    let retained = parent.join("note.txt");
    fs::write(&retained, "keep").unwrap();
    c.recover(false).unwrap();
    assert_eq!(fs::read(retained).unwrap(), b"keep");
    assert!(!parent.join("openai.yaml").exists());
}

fn direct(codex: bool, interrupt: bool) {
    let c = Case::new();
    let (settings, path) = if codex {
        (
            "enabled_harnesses=['claude','codex']\n[skills.a]\nharnesses=['claude']",
            c.paths.codex_home().unwrap().join("config.toml"),
        )
    } else {
        (
            "enabled_harnesses=['codex','antigravity']\n[skills.a]\nharnesses=['codex']",
            c.paths.home().unwrap().join(".gemini/config/skills.json"),
        )
    };
    c.config(settings);
    c.sync();
    let tx = Store::open(&c.paths).unwrap().ledger.active[0].clone();
    let generated = fs::read_to_string(&path).unwrap();
    let unrelated = if codex {
        fs::write(
            c.paths.config_dir().join("mcp.toml"),
            "schema_version=1\n[servers.later]\ncommand='fixture'\nharnesses=['codex']\n",
        )
        .unwrap();
        c.sync();
        let live = fs::read_to_string(&path).unwrap();
        let suffix = live.strip_prefix(&generated).unwrap();
        assert!(suffix.contains("mcp_servers.later"));
        suffix.to_owned()
    } else {
        assert_eq!(generated, r#"{"exclude":["a"]}"#);
        fs::write(&path, r#"{"exclude":["a"],"entries":{"custom":true}}"#).unwrap();
        r#"{"entries":{"custom":true}}"#.to_owned()
    };
    let live = fs::read(&path).unwrap();
    let journal = c
        .paths
        .data_dir()
        .join("backups")
        .join(format!("{tx}.journal.json"));
    let immutable = fs::read(&journal).unwrap();
    if interrupt {
        skills::INTERRUPT_AFTER.set(Some(1));
        assert!(rollback::run(&c.paths, Some(tx.clone()), false, None).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), unrelated);
        assert_eq!(c.pending(), tx);
        let pending = Store::open(&c.paths)
            .unwrap()
            .ledger
            .pending_skills
            .unwrap();
        let undo = serde_json::to_string(&pending.rollback_undo).unwrap();
        assert_eq!(pending.rollback_undo.len(), 1);
        assert!(!undo.contains("custom") && !undo.contains("mcp_servers"));
        // Compensation must still reject edits made after the checkpoint.
        let edited = format!("{unrelated}  ");
        fs::write(&path, &edited).unwrap();
        assert!(c.recover(false).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), edited);
        assert_eq!(c.pending(), tx);
        fs::write(&path, &unrelated).unwrap();
        c.recover(false).unwrap();
        assert_eq!(fs::read(&path).unwrap(), live);
        let state = Store::open(&c.paths).unwrap().ledger;
        assert!(state.pending_skills.is_none() && state.active.contains(&tx));
    }
    rollback::run(&c.paths, Some(tx.clone()), false, None).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), unrelated);
    assert_eq!(fs::read(journal).unwrap(), immutable);
    let state = Store::open(&c.paths).unwrap().ledger;
    assert!(state.pending_skills.is_none() && !state.active.contains(&tx));
    assert_eq!(state.active.len(), usize::from(codex));
}
#[test]
fn r4_block_012_codex_direct() {
    direct(true, false)
}
#[test]
fn r4_block_012_codex_abort() {
    direct(true, true)
}
#[test]
fn r4_block_012_gemini_direct() {
    direct(false, false)
}
#[test]
fn r4_block_012_gemini_abort() {
    direct(false, true)
}

#[test]
fn r4_warn_007_empty_reservation_replacement() {
    replacement_at("area-created");
}

#[test]
fn r4_warn_007_bound_reservation_replacement() {
    replacement_at("area-bound");
}

fn replacement_at(point: &'static str) {
    let c = Case::new();
    let link = c.link(true);
    skills::FAIL_AT.set(Some(point));
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| c.install(&link))).is_err());
    let area = sibling(c.live.parent().unwrap());
    let saved = area.with_file_name("moved");
    fs::rename(&area, &saved).unwrap();
    skills::make_dir(&area).unwrap();
    let replacement = skills::artifact::identity(&area).unwrap();
    let tx = c.pending();
    for applied in [false, true] {
        let result = c.recover(applied);
        assert_eq!(skills::artifact::identity(&area).unwrap(), replacement);
        assert!(result.is_err());
        assert_eq!(c.pending(), tx);
        assert!(saved.is_dir());
    }
    fs::rename(&area, area.with_file_name("independent")).unwrap();
    if point == "area-bound" {
        fs::rename(saved, &area).unwrap();
    } else {
        // Even the original reservation is ambiguous before its identity
        // checkpoint. Recovery may proceed once that name is vacated.
        fs::rename(&saved, &area).unwrap();
        assert!(c.recover(false).is_err());
        assert!(area.is_dir());
        fs::rename(&area, saved).unwrap();
    }
    c.recover(false).unwrap();
    assert!(Store::open(&c.paths)
        .unwrap()
        .ledger
        .pending_skills
        .is_none());
}

fn policy_intent(c: &Case) -> skills::Pending {
    c.config("enabled_harnesses=['codex']\n[skills.a]\nmanual_only=true");
    skills::FAIL_AT.set(Some("intent"));
    assert!(sync::run(&c.paths, false, vec![]).is_err());
    let pending = Store::open(&c.paths)
        .unwrap()
        .ledger
        .pending_skills
        .unwrap();
    assert_eq!(pending.in_flight, Some(0));
    assert!(!pending.identities.contains_key(&c.src.join("agents")));
    pending
}

fn independent_policy(applied: bool) {
    let c = Case::new();
    let parent = c.src.join("agents");
    let file = parent.join("openai.yaml");
    let link = c.paths.home().unwrap().join(".agents/skills/a");
    let ledger = c.paths.data_dir().join("state.json");
    let pending = policy_intent(&c);
    assert!(!parent.exists());
    let evidence = fs::read(&ledger).unwrap();
    let bytes = b"policy:\n  allow_implicit_invocation: false\n";
    assert_eq!(
        pending.files[&file],
        [None, skills::fingerprint(Some(bytes))]
    );
    fs::create_dir(&parent).unwrap();
    fs::write(&file, bytes).unwrap();
    let identity = skills::artifact::identity(&parent).unwrap();
    let stamp = file.metadata().unwrap().modified().unwrap();
    let parent_stamp = parent.metadata().unwrap().modified().unwrap();

    let result = c.recover(applied);
    assert_eq!(fs::read(&file).unwrap(), bytes);
    assert_eq!(file.metadata().unwrap().modified().unwrap(), stamp);
    assert_eq!(skills::artifact::identity(&parent).unwrap(), identity);
    assert_eq!(parent.metadata().unwrap().modified().unwrap(), parent_stamp);
    assert!(result.is_err());
    assert_eq!(
        fs::symlink_metadata(&link).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    assert_eq!(fs::read(&ledger).unwrap(), evidence);

    let moved = c.src.join("independent");
    fs::rename(&parent, &moved).unwrap();
    c.recover(applied).unwrap();
    let state = Store::open(&c.paths).unwrap().ledger;
    assert!(state.pending_skills.is_none());
    assert_eq!(state.active.contains(&pending.tx_id), applied);
    assert_eq!(link.exists(), applied);
    if applied {
        assert_eq!(fs::read(&file).unwrap(), bytes);
        rollback::run(&c.paths, None, false, None).unwrap();
    }
    assert!(!parent.exists());
    assert_eq!(skills::artifact::identity(&moved).unwrap(), identity);
    assert_eq!(fs::read(moved.join("openai.yaml")).unwrap(), bytes);
}

#[test]
fn r5_block_013_apply_refuses_unclaimed_parent() {
    independent_policy(true)
}

#[test]
fn r5_block_013_abort_refuses_unclaimed_parent() {
    independent_policy(false)
}

#[test]
fn r5_block_013_preexisting_parent_remains_user_owned() {
    let c = Case::new();
    let parent = c.src.join("agents");
    fs::create_dir(&parent).unwrap();
    let identity = skills::artifact::identity(&parent).unwrap();
    policy_intent(&c);
    c.recover(true).unwrap();
    assert!(parent.join("openai.yaml").is_file());
    rollback::run(&c.paths, None, false, None).unwrap();
    assert_eq!(skills::artifact::identity(&parent).unwrap(), identity);
    assert!(fs::read_dir(parent).unwrap().next().is_none());
}
