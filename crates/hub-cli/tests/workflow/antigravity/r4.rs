use super::*;
use std::collections::BTreeMap;

fn snapshot(f: &Fixture) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    for item in fs::read_dir(f.paths.data_dir().join("backups")).unwrap() {
        let path = item.unwrap().path();
        files.insert(path.clone(), fs::read(path).unwrap());
    }
    let state = f.paths.data_dir().join("state.json");
    files.insert(state.clone(), fs::read(state).unwrap());
    files
}

fn expire_first(f: &Fixture, ledger: &mut Value) {
    let tx = ledger["active"].as_array_mut().unwrap().remove(0);
    fs::remove_file(journal_path(f, tx.as_str().unwrap())).unwrap();
}

#[cfg(unix)]
fn retired_link(partial: bool) -> (Fixture, PathBuf) {
    use std::os::unix::fs::symlink;
    let f = fixture();
    enable(&f, "'claude'");
    let home = f.home.path();
    let claude = home.join(".claude.json");
    let target = home.join("custom/config.toml");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, "{}").unwrap();
    symlink(&target, &claude).unwrap();
    configure(
        &f,
        "[servers.github]\ncommand='github'\nharnesses=['claude']",
    );
    f.run_with_codex_home(&home.join("earlier"), &["sync"], 0);
    fs::remove_file(&claude).unwrap();
    let (state, _) = legacy_state(&f);
    let mut ledger = read_json(&state);
    let path = ledger["targets"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    expire_first(&f, &mut ledger);
    fs::write(&target, "[mcp_servers.github]\ncommand='external'\n").unwrap();
    enable(&f, "'codex'");
    if partial {
        // Recreate a later Codex transaction for another server at this
        // destination, with the older path-only ownership still present.
        let old = ledger["targets"][&path]["keys"]["github"].clone();
        ledger["targets"] = json!({});
        write_private(&state, &ledger);
        configure(&f, "[servers.linear]\ncommand='linear'");
        f.run(&["sync"], 0);
        let (_, journal) = legacy_state(&f);
        ledger = read_json(&state);
        let mut record = read_json(&journal);
        for side in ["before", "after"] {
            record["files"][0][side]["keys"]["github"] = old.clone();
        }
        write_private(&journal, &record);
        ledger["targets"][&path]["keys"]["github"] = old;
    }
    write_private(&state, &ledger);
    configure(
        &f,
        concat!(
            "[servers.github]\ncommand='github'\nharnesses=['claude']\n",
            "[servers.linear]\ncommand='linear'"
        ),
    );
    (f, target)
}

#[cfg(unix)]
#[test]
fn block_006_retired_link_complete_expiry() {
    refuse_replacement(false);
}

#[cfg(unix)]
#[test]
fn block_006_retired_link_partial_expiry() {
    refuse_replacement(true);
}

#[cfg(unix)]
fn refuse_replacement(partial: bool) {
    let (f, target) = retired_link(partial);
    let before = snapshot(&f);
    let original = fs::read(&target).unwrap();
    for args in [&["sync"][..], &["sync", "--dry-run"], &["status", "--json"]] {
        f.run(args, 1);
        assert_eq!(fs::read(&target).unwrap(), original);
        assert_eq!(snapshot(&f), before);
    }
    configure(&f, "[servers.github]\ncommand='replacement'");
    f.run(&["sync"], 1);
    assert_eq!(fs::read(target).unwrap(), original);
    assert_eq!(snapshot(&f), before);
}

#[cfg(unix)]
#[test]
fn block_006_unrelated_sync_never_persists_inference() {
    let (f, target) = retired_link(false);
    let state = f.paths.data_dir().join("state.json");
    let before = read_json(&state);
    let path = before["targets"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap();
    enable(&f, "'antigravity'");
    f.run(&["sync"], 0);
    assert_eq!(read_json(&state)["targets"][path], before["targets"][path]);
    enable(&f, "'codex'");
    let original = fs::read(&target).unwrap();
    f.run(&["sync"], 1);
    assert_eq!(fs::read(&target).unwrap(), original);
}

fn later_legacy_url(same_target: bool) -> (Fixture, String, String) {
    let f = fixture();
    enable(&f, "'claude'");
    configure(&f, "[servers.github]\ncommand='github'");
    f.run(&["sync"], 0);
    if same_target {
        configure(
            &f,
            concat!(
                "[servers.github]\ncommand='github'\n",
                "[servers.linear]\nurl='http://mcp-service:8080/mcp'"
            ),
        );
    } else {
        enable(&f, "'codex'");
        configure(&f, "[servers.linear]\nurl='http://mcp-service:8080/mcp'");
    }
    f.run(&["sync"], 0);
    let state = f.paths.data_dir().join("state.json");
    let mut ledger = read_json(&state);
    let a = ledger["active"][0].as_str().unwrap().to_owned();
    let b = ledger["active"][1].as_str().unwrap().to_owned();
    let journal = journal_path(&f, &b);
    let mut record = read_json(&journal);
    let file = &mut record["files"][0];
    let path = file["path"].as_str().unwrap().to_owned();
    let live = fs::read_to_string(&path)
        .unwrap()
        .replace("mcp-service", "mcp_service");
    fs::write(&path, live).unwrap();
    file["edits"]["linear"]["new"]["url"] = OLD_URL.into();
    let hash = canonical_hash(&file["edits"]["linear"]["new"], &[]);
    file["after"]["keys"]["linear"]["sha256"] = hash.clone().into();
    ledger["targets"][&path]["keys"]["linear"]["sha256"] = hash.into();
    write_private(&state, &ledger);
    write_private(&journal, &record);
    (f, a, b)
}

#[test]
fn warn_004_rollback_skips_unrelated_legacy_payload() {
    let (f, a, b) = later_legacy_url(false);
    let path = f.home.path().join("custom/config.toml");
    let before = fs::read(&path).unwrap();
    let later = journal_path(&f, &b);
    let original = fs::read(&later).unwrap();
    assert!(!f.run(&["rollback", "--tx", &a], 0).contains(OLD_URL));
    assert_eq!(ledger(&f)["active"], json!([b]));
    let claude = read_json(&f.home.path().join(".claude.json"));
    assert_eq!(claude["mcpServers"], json!({}));
    let output = f.run(&["rollback", "--tx", &b], 1);
    assert!(output.contains("cannot sync") && !output.contains(OLD_URL));
    assert_eq!(fs::read(later).unwrap(), original);
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn warn_004_same_file_checks_touched_names_without_replay() {
    let (f, a, b) = later_legacy_url(true);
    let path = journal_path(&f, &b);
    let original = read_json(&path);
    let mut conflict = original.clone();
    conflict["files"][0]["after"]["choices"]["GITHUB"] = "exclude".into();
    write_private(&path, &conflict);
    let before = snapshot(&f);
    let output = f.run(&["rollback", "--tx", &a], 1);
    assert!(output.contains("later changes") && !output.contains(OLD_URL));
    assert_eq!(snapshot(&f), before);
    write_private(&path, &original);
    assert!(!f.run(&["rollback", "--tx", &a], 0).contains(OLD_URL));
    let doc = read_json(&f.home.path().join(".claude.json"));
    assert_eq!(
        doc["mcpServers"],
        json!({"linear":{"type":"http","url":OLD_URL}})
    );
}

#[test]
fn warn_005_moved_codex_home_isolated_from_other_transactions() {
    inactive_legacy(false);
}

#[cfg(unix)]
#[test]
fn warn_005_linked_destination_with_expired_key_is_isolated() {
    inactive_legacy(true);
}

fn inactive_legacy(linked: bool) {
    let f = fixture();
    let old_home = f.home.path().join("earlier");
    let old = old_home.join("config.toml");
    fs::create_dir(&old_home).unwrap();
    #[cfg(unix)]
    if linked {
        let file = f.home.path().join("settings.toml");
        fs::write(&file, "").unwrap();
        std::os::unix::fs::symlink(file, &old).unwrap();
    }
    enable(&f, "'codex'");
    configure(&f, "[servers.github]\ncommand='github'");
    f.run_with_codex_home(&old_home, &["sync"], 0);
    if linked {
        configure(
            &f,
            "[servers.github]\ncommand='github'\n[servers.linear]\ncommand='linear'",
        );
        f.run_with_codex_home(&old_home, &["sync"], 0);
    }
    enable(&f, "'claude'");
    configure(&f, "[servers.sentry]\ncommand='sentry'");
    f.run(&["sync"], 0);
    let (state, _) = legacy_state(&f);
    let mut data = read_json(&state);
    expire_first(&f, &mut data);
    write_private(&state, &data);
    let old_path = fs::canonicalize(&old).unwrap();
    let path = old_path.to_str().unwrap();
    let previous = data["targets"][path].clone();
    assert!(previous["keys"]["github"].is_object());
    let raw = fs::read(&old).unwrap();
    let tx = data["active"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .as_str()
        .unwrap();
    f.run(&["status", "--json"], 0);
    f.run(&["sync"], 0);
    f.run(&["rollback", "--prune"], 0);
    f.run(&["rollback", "--tx", tx], 0);
    f.run(&["sync"], 0);
    assert_eq!(read_json(&state)["targets"][path], previous);
    assert_eq!(fs::read(&old).unwrap(), raw);
    if linked {
        enable(&f, "'codex'");
        let before = snapshot(&f);
        f.run_with_codex_home(&old_home, &["sync"], 1);
        assert_eq!(snapshot(&f), before);
        assert_eq!(fs::read(&old).unwrap(), raw);
    }
}

#[test]
fn info_001_oversized_private_header_blocks_pruning_before_any_write() {
    let f = json_fixture(true);
    f.run(&["sync"], 0);
    let state = ledger(&f);
    let file = journal_path(&f, state["active"][0].as_str().unwrap());
    let mut record = read_json(&file);
    record["created_at"] = 1.into();
    record["files"][0]["path"] = format!("/{}", "x".repeat(9 * 1024 * 1024)).into();
    write_private(&file, &record);
    let before = snapshot(&f);
    f.run(&["rollback", "--prune"], 1);
    assert!(snapshot(&f) == before);
}

#[test]
fn warn_005_explicit_pending_recovery_leaves_inactive_records_alone() {
    for decision in ["applied", "aborted"] {
        let (f, state, _) = old_http_transaction(true);
        let mut ledger = read_json(&state);
        let tx = ledger["pending"]["tx_id"].as_str().unwrap().to_owned();
        let old = f.home.path().join("earlier/config.toml");
        let key = old.to_str().unwrap();
        let mut inactive = ledger["pending"]["after"].clone();
        inactive["keys"]["github"]["last_tx"] = "expired".into();
        ledger["targets"][key] = inactive.clone();
        write_private(&state, &ledger);
        assert!(!f
            .run(&["rollback", "--tx", &tx, "--recover", decision], 0)
            .contains(OLD_URL));
        let after = read_json(&state);
        assert!(after.get("pending").is_none());
        assert_eq!(after["targets"][key], inactive);
        assert!(!old.exists());
    }
}

#[test]
fn block_006_inference_cannot_restore_a_missing_key() {
    let f = json_fixture(true);
    f.run(&["sync"], 0);
    let (state, _) = legacy_state(&f);
    let mut data = read_json(&state);
    expire_first(&f, &mut data);
    write_private(&state, &data);
    fs::write(&f.target, "{}").unwrap();
    let before = snapshot(&f);
    f.run(&["sync"], 1);
    assert_eq!(snapshot(&f), before);
    assert_eq!(fs::read_to_string(f.target).unwrap(), "{}");
}

#[test]
fn verified_legacy_codex_upgrade_preserves_live_toggle() {
    let f = fixture();
    enable(&f, "'codex'");
    configure(&f, "[servers.github]\ncommand='github'");
    f.run(&["sync"], 0);
    let (state, _) = legacy_state(&f);
    let mut data = read_json(&state);
    expire_first(&f, &mut data);
    write_private(&state, &data);
    let target = f.home.path().join("custom/config.toml");
    let live = "[mcp_servers.github]\ncommand='github'\nenabled=false\n";
    fs::write(&target, live).unwrap();
    f.run(&["sync"], 0);
    assert_eq!(fs::read_to_string(&target).unwrap(), live);
    let stored = read_json(&state);
    assert_eq!(
        stored["targets"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap()["harness"],
        "codex"
    );
    assert_eq!(stored["active"], json!([]));
}

#[test]
fn invalid_newer_history_identity_prevents_rollback() {
    let (f, a, b) = later_legacy_url(false);
    let file = journal_path(&f, &b);
    let original = read_json(&file);
    let claude = f.home.path().join(".claude.json");
    let live = fs::read(&claude).unwrap();
    for mismatch in ["transaction", "target", "harness", "count"] {
        let mut journal = original.clone();
        match mismatch {
            "transaction" => journal["tx_id"] = "other".into(),
            "target" => journal["files"][0]["path"] = json!(f.home.path().join("other.toml")),
            "harness" => journal["files"][0]["harness"] = "claude".into(),
            _ => journal["files"] = json!([]),
        }
        write_private(&file, &journal);
        let before = snapshot(&f);
        let output = f.run(&["rollback", "--tx", &a], 1);
        assert!(output.contains("invalid ownership") && !output.contains(OLD_URL));
        assert_eq!(fs::read(&claude).unwrap(), live);
        assert_eq!(snapshot(&f), before);
    }
}
