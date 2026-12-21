use super::*;
use hub_core::state::canonical_hash;
use std::path::Path;

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn write_private(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
    assert_private_file(path).unwrap();
}

fn journal_path(f: &Fixture, tx: &str) -> PathBuf {
    f.paths
        .data_dir()
        .join("backups")
        .join(format!("{tx}.journal.json"))
}

// The original Claude-only ledger bound keys and collision choices to a
// resolved path. Only the journal file patch carried the harness name.
fn legacy_state(f: &Fixture) -> (PathBuf, PathBuf) {
    let state = f.paths.data_dir().join("state.json");
    let mut ledger = read_json(&state);
    let journal = journal_path(f, ledger["active"][0].as_str().unwrap());
    let mut record = read_json(&journal);
    let file = &mut record["files"][0];
    let path = file["path"].as_str().unwrap().to_owned();
    ledger["targets"][&path]
        .as_object_mut()
        .unwrap()
        .shift_remove("harness");
    for side in ["before", "after"] {
        file[side].as_object_mut().unwrap().shift_remove("harness");
    }
    write_private(&journal, &record);
    write_private(&state, &ledger);
    (state, journal)
}

#[cfg(unix)]
#[test]
fn removed_claude_link_does_not_release_legacy_keys_or_choices() {
    use std::os::unix::fs::symlink;
    for choices_only in [false, true] {
        let f = fixture();
        let shared = f.home.path().join("fixture.json");
        let claude = f.home.path().join(".claude.json");
        let initial = if choices_only {
            json!({"mcpServers":{"github":{"command":"external"}}})
        } else {
            json!({})
        };
        fs::write(&shared, initial.to_string()).unwrap();
        symlink(&shared, &claude).unwrap();
        enable(&f, "'claude'");
        configure(
            &f,
            "[servers.github]\ncommand='github'\nharnesses=['claude']",
        );
        if choices_only {
            f.run(&["sync", "--collision", "github=exclude"], 0);
        } else {
            f.run(&["sync"], 0);
        }
        let (state, journal) = legacy_state(&f);
        fs::remove_file(&claude).unwrap();
        fs::create_dir_all(f.target.parent().unwrap()).unwrap();
        symlink(&shared, &f.target).unwrap();
        enable(&f, "'antigravity'");
        let files = [&shared, &state, &journal];
        let before = files.map(|path| fs::read(path).unwrap());
        for args in [&["sync"][..], &["sync", "--dry-run"], &["status", "--json"]] {
            f.run(args, 1);
            assert_eq!(files.map(|path| fs::read(path).unwrap()), before);
            assert_eq!(fs::read_dir(journal.parent().unwrap()).unwrap().count(), 1);
            assert!(f.target.is_symlink());
        }
    }
}

#[test]
fn claude_upgrade_binds_legacy_state_without_rewriting_the_harness() {
    for expired in [false, true] {
        let f = json_fixture(true);
        f.run(&["sync"], 0);
        let (state, journal) = legacy_state(&f);
        if expired {
            fs::remove_file(&journal).unwrap();
            let mut ledger = read_json(&state);
            ledger["active"] = json!([]);
            write_private(&state, &ledger);
        }
        let before = fs::read(&f.target).unwrap();
        let original = fs::read(&state).unwrap();
        f.run(&["status", "--json"], 0);
        f.run(&["sync", "--dry-run"], 0);
        assert_eq!(fs::read(&state).unwrap(), original);
        f.run(&["sync"], 0);
        let ledger = read_json(&state);
        let owner = ledger["targets"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap();
        assert_eq!(owner["harness"], "claude");
        assert_eq!(fs::read(&f.target).unwrap(), before);
        if !expired {
            f.run(&["rollback"], 0);
            assert_eq!(f.document()["mcpServers"], json!({}));
        }
    }
}

#[test]
fn conflicting_legacy_journal_owners_are_refused() {
    let f = json_fixture(true);
    f.run(&["sync"], 0);
    configure(
        &f,
        "[servers.github]\ncommand='github'\n[servers.linear]\ncommand='linear'",
    );
    f.run(&["sync"], 0);
    let (state, first) = legacy_state(&f);
    let mut old = read_json(&first);
    old["files"][0]["harness"] = "antigravity".into();
    write_private(&first, &old);
    let before = fs::read(&state).unwrap();
    let target = fs::read(&f.target).unwrap();
    f.run(&["sync"], 1);
    assert_eq!(fs::read(state).unwrap(), before);
    assert_eq!(fs::read(f.target).unwrap(), target);
}

#[cfg(unix)]
#[test]
fn conflicting_migration_link_cannot_hide_a_canonical_alias() {
    use std::os::unix::fs::symlink;
    let f = fixture();
    enable(&f, "'claude'");
    configure(
        &f,
        "[servers.linear]\nurl='https://linear.example.invalid/mcp'",
    );
    let claude = f.home.path().join(".claude.json");
    let legacy = f.home.path().join(".gemini/antigravity/mcp_config.json");
    let other = f.home.path().join("fixture.json");
    fs::create_dir_all(f.target.parent().unwrap()).unwrap();
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    let raw = r#"{"mcpServers":{}}"#;
    fs::write(&f.target, raw).unwrap();
    fs::write(&other, "{}").unwrap();
    symlink(&f.target, &claude).unwrap();
    symlink(&other, &legacy).unwrap();
    for args in [&["sync"][..], &["status", "--json"], &["sync", "--dry-run"]] {
        f.run(args, 1);
        assert_eq!(fs::read_to_string(&f.target).unwrap(), raw);
        assert_eq!(fs::read_to_string(&other).unwrap(), "{}");
        assert!(claude.is_symlink() && legacy.is_symlink());
        no_transaction(&f);
    }
}

const OLD_URL: &str = "http://mcp_service:8080/mcp";

// Start from a real private transaction, then emulate the older URL policy
// and recompute the hashes it would have recorded.
fn old_http_transaction(pending: bool) -> (Fixture, PathBuf, PathBuf) {
    let f = fixture();
    enable(&f, "'claude'");
    configure(&f, "[servers.github]\nurl='http://mcp-service:8080/mcp'");
    f.run(&["sync"], 0);
    let (state, journal) = legacy_state(&f);
    let mut ledger = read_json(&state);
    let mut record = read_json(&journal);
    let file = &mut record["files"][0];
    let path = file["path"].as_str().unwrap().to_owned();
    let entry = json!({"type":"http","url":OLD_URL});
    let hash = canonical_hash(&entry, &[]);
    fs::write(&path, json!({"mcpServers":{"github":entry}}).to_string()).unwrap();
    file["edits"]["github"]["new"] = entry;
    file["after"]["keys"]["github"]["sha256"] = hash.clone().into();
    if pending {
        ledger["pending"] = json!({"tx_id":ledger["active"][0],"rollback":false,"path":path,
            "after":file["after"],"expected":{"github":hash}});
        ledger["active"] = json!([]);
        ledger["targets"] = json!({});
    } else {
        ledger["targets"][&path] = file["after"].clone();
    }
    write_private(&state, &ledger);
    write_private(&journal, &record);
    enable(&f, "'antigravity'");
    configure(&f, "[servers.linear]\ncommand='linear'");
    (f, state, journal)
}

#[test]
fn retained_old_url_allows_unrelated_sync_but_never_replay() {
    let (f, state, journal) = old_http_transaction(false);
    let original = fs::read(&journal).unwrap();
    let claude = f.home.path().join(".claude.json");
    let target = fs::read(&claude).unwrap();
    let tx = read_json(&state)["active"][0].as_str().unwrap().to_owned();
    assert!(!f.run(&["sync"], 0).contains(OLD_URL));
    assert_eq!(strict(&f)["mcpServers"]["linear"]["command"], "linear");
    assert!(!f.run(&["status", "--json"], 0).contains(OLD_URL));
    let before = fs::read(&state).unwrap();
    let error = f.run(&["rollback", "--tx", &tx], 1);
    assert!(error.contains("secret") && !error.contains(OLD_URL));
    assert_eq!(fs::read(&state).unwrap(), before);
    assert_eq!(fs::read(&journal).unwrap(), original);
    assert_eq!(fs::read(claude).unwrap(), target);
}

#[test]
fn prune_expires_a_private_old_url_without_replaying_it() {
    let (f, state, journal) = old_http_transaction(false);
    let mut record = read_json(&journal);
    record["created_at"] = 1.into();
    write_private(&journal, &record);
    let output = f.run(&["rollback", "--prune"], 0);
    assert!(output.contains("Pruned 1") && !output.contains(OLD_URL));
    assert!(!journal.exists());
    assert_eq!(read_json(&state)["active"], json!([]));
}

#[test]
fn pending_old_url_recovers_only_metadata_and_binds_the_owner() {
    let (f, state, journal) = old_http_transaction(true);
    // Automatic recovery requires distinct before/after images of an
    // already-owned key. The earlier transaction has aged out of retention.
    let mut ledger = read_json(&state);
    let mut record = read_json(&journal);
    let file = &mut record["files"][0];
    let old = json!({"command":"github"});
    let hash = canonical_hash(&old, &[]);
    let prior = json!({"keys":{"github":{"sha256":hash,"last_tx":"expired"}},"choices":{}});
    ledger["targets"][file["path"].as_str().unwrap()] = prior.clone();
    ledger["pending"]["previous"] = json!({"github":hash});
    file["before"] = prior;
    file["edits"]["github"]["previous"] = old;
    write_private(&state, &ledger);
    write_private(&journal, &record);
    let before = fs::read(&state).unwrap();
    let record = read_json(&journal);
    let path = record["files"][0]["path"].as_str().unwrap();
    let target = fs::read(path).unwrap();
    assert!(!f.run(&["status", "--json"], 2).contains(OLD_URL));
    assert_eq!(fs::read(&state).unwrap(), before);
    assert!(!f.run(&["sync"], 0).contains(OLD_URL));
    let ledger = read_json(&state);
    assert!(ledger.get("pending").is_none());
    assert_eq!(ledger["targets"][path]["harness"], "claude");
    assert_eq!(ledger["active"][0], record["tx_id"]);
    assert_eq!(fs::read(path).unwrap(), target);
    assert_eq!(read_json(&journal), record);
}

#[test]
fn retained_antigravity_metadata_identifies_an_unbound_writer() {
    let f = json_fixture(false);
    f.run(&["sync"], 0);
    let (state, journal) = legacy_state(&f);
    let record = read_json(&journal);
    let path = record["files"][0]["path"].as_str().unwrap();
    f.run(&["sync"], 0);
    assert_eq!(read_json(&state)["targets"][path]["harness"], "antigravity");
    f.run(&["rollback"], 0);
    assert_eq!(strict(&f)["mcpServers"], json!({}));
}

#[test]
fn mismatched_pending_metadata_never_changes_the_ledger() {
    let (f, state, journal) = old_http_transaction(true);
    let original = read_json(&journal);
    let ledger = read_json(&state);
    for mismatch in ["path", "tx", "extra-file", "ownership"] {
        let mut record = original.clone();
        let mut pending = ledger.clone();
        match mismatch {
            "path" => record["files"][0]["path"] = json!(f.target),
            "tx" => record["tx_id"] = "other".into(),
            "extra-file" => record["files"] = json!([record["files"][0], record["files"][0]]),
            _ => pending["pending"]["after"]["harness"] = "antigravity".into(),
        }
        write_private(&journal, &record);
        write_private(&state, &pending);
        let before = fs::read(&state).unwrap();
        let output = f.run(&["sync"], 1);
        assert!(!output.contains(OLD_URL));
        assert_eq!(fs::read(&state).unwrap(), before);
        assert_eq!(read_json(&journal), record);
        assert!(!f.target.exists());
    }
}

#[test]
fn ambiguous_legacy_first_claim_needs_explicit_confirmation_without_replay() {
    for decision in ["applied", "aborted"] {
        let (f, state, journal) = old_http_transaction(true);
        let before = fs::read(&state).unwrap();
        let record = read_json(&journal);
        let tx = record["tx_id"].as_str().unwrap();
        let path = record["files"][0]["path"].as_str().unwrap();
        let target = fs::read(path).unwrap();
        for args in [&["status", "--json"][..], &["sync"]] {
            let output = f.run(args, 1);
            assert!(output.contains("recover") && !output.contains(OLD_URL));
            assert_eq!(fs::read(&state).unwrap(), before);
        }
        let output = f.run(&["rollback", "--tx", tx, "--recover", decision], 0);
        assert!(!output.contains(OLD_URL));
        let ledger = read_json(&state);
        assert!(ledger.get("pending").is_none());
        assert_eq!(fs::read(path).unwrap(), target);
        if decision == "applied" {
            assert_eq!(ledger["targets"][path]["harness"], "claude");
            assert_eq!(ledger["active"], json!([tx]));
            assert_eq!(read_json(&journal), record);
            assert!(!f.run(&["rollback"], 1).contains(OLD_URL));
        } else {
            assert_eq!(ledger["active"], json!([]));
            assert!(!journal.exists());
        }
    }
}

#[test]
fn pr4_codex_ledger_upgrades_after_partial_or_complete_journal_expiry() {
    for expired in [1, 2] {
        let f = fixture();
        enable(&f, "'codex'");
        configure(&f, "[servers.github]\ncommand='github'");
        f.run(&["sync"], 0);
        configure(
            &f,
            "[servers.github]\ncommand='github'\n[servers.linear]\ncommand='linear'",
        );
        f.run(&["sync"], 0);
        let (state, _) = legacy_state(&f);
        let mut ledger = read_json(&state);
        for tx in ledger["active"].as_array_mut().unwrap().drain(..expired) {
            fs::remove_file(journal_path(&f, tx.as_str().unwrap())).unwrap();
        }
        write_private(&state, &ledger);
        let codex = f.home.path().join("custom/config.toml");
        let before = fs::read(&codex).unwrap();
        f.run(&["sync"], 0);
        let ledger = read_json(&state);
        let owner = ledger["targets"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap();
        assert_eq!(owner["harness"], "codex");
        assert_eq!(fs::read(&codex).unwrap(), before);
    }
}

#[path = "r4.rs"]
mod r4;
