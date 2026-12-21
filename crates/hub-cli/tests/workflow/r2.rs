use super::{fs, json, ledger, Fixture, Value};
use hub_adapters::{ClaudeAdapter, HarnessAdapter};
use hub_core::state::Store;

fn embedded_assignment(shell: Option<&str>, input: impl Fn(u8) -> String) {
    let f = Fixture::new();
    f.configure("command='managed'");
    for (stage, args, code) in [
        (1, &["status", "--json"][..], 2),
        (2, &["sync", "--dry-run", "--collision", "demo=takeover"], 2),
        (3, &["sync", "--collision", "demo=takeover"], 1),
    ] {
        let entry = match shell {
            Some(command) => json!({"command":command,"args":["-c",input(stage)]}),
            None => json!({"type":"http","url":input(stage)}),
        };
        f.seed(&json!({"mcpServers":{"demo":entry}}));
        let before = fs::read(&f.target).unwrap();
        assert!(f.run(args, code).contains("<REDACTED>"));
        assert!(!f.paths.data_dir().join("state.json").exists());
        assert!(!f.paths.data_dir().join("backups").exists());
        assert_eq!(fs::read(&f.target).unwrap(), before);
        f.check_storage();
    }
    let forward = Fixture::new();
    forward.configure("command='previous'");
    forward.run(&["sync"], 0);
    let before = fs::read(&forward.target).unwrap();
    let state = ledger(&forward);
    for (stage, args, code) in [
        (4, &["status", "--json"][..], 2),
        (5, &["sync", "--dry-run"], 2),
        (6, &["sync"], 1),
    ] {
        forward.configure(&match shell {
            Some(command) => format!("command='{command}'\nargs=['-c','{}']", input(stage)),
            None => format!("url='{}'", input(stage)),
        });
        assert!(forward.run(args, code).contains("<REDACTED>"));
        assert_eq!(fs::read(&forward.target).unwrap(), before);
        assert_eq!(ledger(&forward), state);
        // The authored config is input. Check every runtime file and journal.
        forward.configure("command='previous'");
        forward.check_storage();
    }
}

#[test]
fn r2_embedded_shell_assignments_never_leave_the_source() {
    embedded_assignment(Some("sh"), |stage| {
        format!("true;API_TOKEN=SYNTHETIC_S{stage} fixture")
    });
}

#[test]
fn r2_url_parameters_never_leave_the_source() {
    embedded_assignment(None, |stage| {
        format!("https://example.invalid/mcp;token=SYNTHETIC_U{stage}")
    });
}

#[test]
fn r2_assignment_boundaries_use_one_display_and_admission_rule() {
    for separator in [";", "&", "|", ",", "?", "#", " ", "\t", "&&", "||"] {
        let input = format!("a=1{separator}ToKeN=SYNTHETIC_B");
        let entry = json!({"command":"sh","args":["-c",input]});
        assert!(!hub_core::state::safe_entry(&entry), "{separator:?}");
        assert!(!hub_core::redact::json(&entry)
            .to_string()
            .contains("SYNTHETIC"));
        assert!(!hub_core::redact::text(&input).contains("SYNTHETIC"));
    }
}

#[test]
fn r2_scoped_package_switch_is_visible_in_both_directions() {
    let f = Fixture::new();
    let a = "@modelcontextprotocol/server-filesystem";
    let b = "@modelcontextprotocol/server-github";
    let select = |package: &str| f.configure(&format!("command='npx'\nargs=['{package}']"));
    let check = |diff: &str, old: &str, new: &str| {
        assert!(diff.contains("@@") && diff.contains("demo"));
        assert!(diff.lines().any(|l| l.starts_with('-') && l.contains(old)));
        assert!(diff.lines().any(|l| l.starts_with('+') && l.contains(new)));
    };
    select(a);
    f.run(&["sync"], 0);
    select(b);
    check(&f.run(&["sync", "--dry-run"], 2), a, b);
    let status: Value = serde_json::from_str(&f.run(&["status", "--json"], 2)).unwrap();
    check(status["diff"].as_str().unwrap(), a, b);
    check(&f.run(&["sync"], 0), a, b);
    check(&f.run(&["rollback"], 0), b, a);
    assert_eq!(f.document()["mcpServers"]["demo"]["args"][0], a);
    let sensitive = json!({"args":["--token",a,concat!("@scope/","sk","-example")]});
    let masked = hub_core::redact::json(&sensitive);
    assert!(!masked.to_string().contains(a));
    assert!(!masked.to_string().contains("example"));
    assert!(!hub_core::state::safe_entry(&sensitive));
}

#[test]
fn r2_masked_collisions_match_live_preview_labels_across_case_variants() {
    let f = Fixture::new();
    f.run(&["init"], 0);
    let (a, b) = ("a".repeat(24), "b".repeat(24));
    fs::write(
        f.paths.config_dir().join("mcp.toml"),
        format!("schema_version=1\n[servers.{a}]\ncommand='a'\n[servers.{b}]\ncommand='b'"),
    )
    .unwrap();
    // Reverse lexical order of the live names.
    let upper = b.to_ascii_uppercase();
    f.seed(&json!({"mcpServers":{(a.clone()):{"command":"first"},(upper.clone()):{"command":"second"}}}));
    let output = f.run(&["status", "--json"], 2);
    let status: Value = serde_json::from_str(&output).unwrap();
    let labels = status["FIRST_SYNC_COLLISION"].as_array().unwrap();
    assert_eq!(labels.len(), 2);
    assert_ne!(labels[0], labels[1]);
    for (label, command) in labels.iter().zip(["first", "second"]) {
        let name = label.as_str().unwrap();
        assert!(name.starts_with("<REDACTED>#"));
        assert_eq!(status["preview"]["mcpServers"][name]["command"], command);
    }
    for text in [
        f.run(&["status"], 2),
        f.run(&["sync", "--dry-run"], 2),
        f.run(&["sync"], 2),
    ] {
        for id in [&a, &b, &upper] {
            assert!(!text.contains(id) && !output.contains(id));
        }
        for label in labels {
            assert!(text.contains(&format!("FIRST_SYNC_COLLISION {}", label.as_str().unwrap())));
        }
    }
}

#[test]
fn r2_promoting_reserved_number_sibling_is_refused_before_install() {
    let f = Fixture::new();
    f.configure("command='managed'");
    f.run(&["sync"], 0);
    let state = ledger(&f);
    let mut value = f.document();
    value["mcpServers"]["$serde_json::private::Number"] = json!({"command":"external"});
    f.seed(&value);
    let before = fs::read(&f.target).unwrap();
    f.run(&["status"], 0);
    fs::write(f.paths.config_dir().join("mcp.toml"), "schema_version=1").unwrap();
    for args in [["sync"], ["rollback"]] {
        assert!(f.run(&args, 1).contains("UnsupportedTargetShape"));
        assert_eq!(fs::read(&f.target).unwrap(), before);
        assert_eq!(ledger(&f), state);
        assert_eq!(
            fs::read_dir(f.paths.data_dir().join("backups"))
                .unwrap()
                .count(),
            1
        );
    }
    f.check_storage();
}

fn drop_missing_owner(change_other: bool) -> Fixture {
    let f = Fixture::new();
    f.configure("command='managed'\n[servers.other]\ncommand='first'");
    f.run(&["sync"], 0);
    f.seed(&json!({"mcpServers":{"other":{"command":"first"}}}));
    let cmd = if change_other { "second" } else { "first" };
    fs::write(
        f.paths.config_dir().join("mcp.toml"),
        format!("schema_version=1\n[servers.other]\ncommand='{cmd}'"),
    )
    .unwrap();
    f.run(&["sync"], 0);
    f
}

fn inverse(f: &Fixture, store: &Store<'_>) -> hub_core::state::FilePatch {
    let journal = store.journal(store.ledger.active.last().unwrap()).unwrap();
    let entries = ClaudeAdapter
        .read_entries(Some(&fs::read(&f.target).unwrap()))
        .unwrap();
    ClaudeAdapter
        .target(f.target.clone(), &entries, &store.ledger.targets[&f.target])
        .rollback(&journal.files[0])
        .unwrap()
        .patch
}

#[cfg(unix)]
#[test]
fn r2_inverse_probe_cannot_acquire_an_external_recreation() {
    use std::os::unix::fs::PermissionsExt;
    let f = drop_missing_owner(true);
    let state = ledger(&f);
    let bin = f.home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let probe = bin.join("claude");
    let external = r#"{"mcpServers":{"demo":{"command":"external"},"other":{"command":"second"}}}"#;
    fs::write(
        &probe,
        format!("#!/bin/sh\nprintf '%s' '{external}' > .claude.json\necho '2.0.0'\n"),
    )
    .unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(f.run(&["rollback"], 1).contains("changing"));
    fs::remove_file(probe).unwrap();
    f.run(&["status"], 0);
    f.run(&["sync"], 0);
    assert_eq!(fs::read_to_string(&f.target).unwrap(), external);
    assert_eq!(ledger(&f), state);
    let store = Store::open(&f.paths).unwrap();
    assert!(!store.ledger.targets[&f.target].keys.contains_key("demo"));
}

#[test]
fn r2_ownership_only_inverse_still_rechecks_absence() {
    let f = drop_missing_owner(false);
    let store = Store::open(&f.paths).unwrap();
    let patch = inverse(&f, &store);
    assert!(patch.edits.is_empty());
    let mut doc = f.document();
    doc["mcpServers"]["demo"] = json!({"command":"external"});
    f.seed(&doc);
    assert!(matches!(
        ClaudeAdapter.apply(&f.paths, store.lock(), &patch),
        Err(hub_core::Error::ConcurrentWrite)
    ));
    assert_eq!(f.document(), doc);
}

#[test]
fn r2_pending_inverse_requires_absence_after_reopen() {
    let f = drop_missing_owner(true);
    let state = ledger(&f);
    let tx = state["active"][1].as_str().unwrap();
    let mut store = Store::open(&f.paths).unwrap();
    let patch = inverse(&f, &store);
    store.begin(tx, true, &patch, &[]).unwrap();
    ClaudeAdapter.apply(&f.paths, store.lock(), &patch).unwrap();
    drop(store);
    let mut doc = f.document();
    doc["mcpServers"]["demo"] = json!({"command":"external"});
    f.seed(&doc);
    let before = fs::read(&f.target).unwrap();
    for args in [
        &["status"][..],
        &["sync"],
        &["rollback"],
        &["rollback", "--tx", tx, "--recover", "applied"],
    ] {
        f.run(args, 1);
        let reopened = ledger(&f);
        assert_eq!(reopened["pending"]["tx_id"], tx);
        assert_eq!(reopened["active"], state["active"]);
        assert_eq!(reopened["targets"], state["targets"]);
        assert_eq!(fs::read(&f.target).unwrap(), before);
    }
    f.run(&["rollback", "--tx", tx, "--recover", "aborted"], 0);
    assert_eq!(ledger(&f), state);
    assert_eq!(fs::read(&f.target).unwrap(), before);
}

#[test]
fn r2_interrupted_inverse_confirmation_only_changes_the_ledger() {
    for decision in ["applied", "aborted"] {
        let f = Fixture::new();
        f.configure("command='first'");
        f.run(&["sync"], 0);
        let first = ledger(&f);
        f.configure("command='second'");
        f.run(&["sync"], 0);
        let second = ledger(&f);
        let tx = second["active"][1].as_str().unwrap();
        let path = f
            .paths
            .data_dir()
            .join("backups")
            .join(format!("{tx}.journal.json"));
        let journal = fs::read(&path).unwrap();
        let mut store = Store::open(&f.paths).unwrap();
        let patch = inverse(&f, &store);
        store.begin(tx, true, &patch, &[]).unwrap();
        if decision == "applied" {
            ClaudeAdapter.apply(&f.paths, store.lock(), &patch).unwrap();
        }
        drop(store);
        assert_eq!(ledger(&f)["pending"]["rollback"], true);
        let before = fs::read(&f.target).unwrap();
        f.run(&["rollback", "--tx", tx, "--recover", decision], 0);
        let expected = if decision == "applied" {
            &first
        } else {
            &second
        };
        assert_eq!(&ledger(&f), expected);
        assert_eq!(fs::read(&path).unwrap(), journal);
        assert_eq!(fs::read(&f.target).unwrap(), before);
        f.check_storage();
    }
}

#[test]
fn r3_shell_defaults_are_refused_in_both_directions() {
    embedded_assignment(Some("sh"), |stage| {
        format!(r#": "${{API_TOKEN:=SYNTHETIC_D{stage}}}"; export API_TOKEN; exec fixture"#)
    });
}

#[test]
fn r3_shell_appends_are_refused_in_both_directions() {
    embedded_assignment(Some("bash"), |stage| {
        format!("export API_TOKEN+=SYNTHETIC_A{stage}; exec fixture")
    });
}

#[test]
fn r3_sensitive_parameter_expansions_and_assignments_are_masked() {
    for operator in [":=", ":-", ":+", ":?", "=", "-", "+", "?", "+="] {
        let script = format!(r#"echo "${{client_secret{operator}SYNTHETIC_X}}""#);
        let entry = json!({"args":["-c",script]});
        assert!(!hub_core::state::safe_entry(&entry), "{operator}");
        assert!(!hub_core::redact::json(&entry)
            .to_string()
            .contains("SYNTHETIC"));
        assert!(!hub_core::redact::text(&script).contains("SYNTHETIC"));
    }
}

#[test]
fn r3_pinned_package_version_changes_are_visible_and_reversible() {
    let f = Fixture::new();
    let (a, b) = ("@acme/mcp@1.2.3", "@acme/mcp@1.2.4");
    let select = |arg: &str| f.configure(&format!("command='npx'\nargs=['{arg}']"));
    let check = |diff: &str, old: &str, new: &str| {
        assert!(diff.lines().any(|l| l.starts_with('-') && l.contains(old)));
        assert!(diff.lines().any(|l| l.starts_with('+') && l.contains(new)));
    };
    select(a);
    f.run(&["sync"], 0);
    select(b);
    check(&f.run(&["sync", "--dry-run"], 2), a, b);
    check(&f.run(&["sync"], 0), a, b);
    check(&f.run(&["rollback"], 0), b, a);
    assert_eq!(f.document()["mcpServers"]["demo"]["args"][0], a);
    let before = fs::read(&f.target).unwrap();
    for arg in [
        concat!("@acme/mcp@", "sk", "-SYNTHETIC_N"),
        concat!("@acme/", "sk", "-SYNTHETIC_P@1.2.3"),
        "@acme/mcp@1.2.3-SYNTHETIC_suffix",
        "@acme/mcp@123456789012345678901234.0.1",
    ] {
        select(arg);
        assert!(f.run(&["sync"], 1).contains("<REDACTED>"));
        assert_eq!(fs::read(&f.target).unwrap(), before);
    }
    let flagged = json!({"args":["--token",a]});
    assert!(!hub_core::state::safe_entry(&flagged));
    assert!(!hub_core::redact::json(&flagged).to_string().contains(a));
    select(a);
    f.check_storage();
}

#[test]
fn r3_earlier_package_journal_can_be_read_and_pruned() {
    // Write the earlier JSON representation directly, bypassing admission.
    let f = Fixture::new();
    f.configure("command='fixture'");
    f.run(&["sync"], 0);
    let tx = "earlier";
    let entry = json!({"command":"npx","args":["@acme/mcp@1.2.3"]});
    let journal = json!({
        "tx_id":tx,"created_at":1,
        "files":[{"harness":"claude","path":f.target,
            "edits":{"demo":{"previous":null,"new":entry}},
            "before":{"keys":{},"choices":{}},
            "after":{"keys":{"demo":{"sha256":hub_core::state::canonical_hash(&entry,&[]),"last_tx":tx}},"choices":{}}
        }]
    });
    let path = std::path::Path::new("backups").join("earlier.journal.json");
    hub_core::fs::CasFileWriter::update_data(&f.paths, &path, |_| {
        Ok(journal.to_string().into_bytes())
    })
    .unwrap();
    let read = Store::open(&f.paths).unwrap().journal(tx).unwrap();
    assert_eq!(read.files[0].edits["demo"].new.as_ref(), Some(&entry));
    f.run(&["sync"], 0);
    assert!(!f.paths.data_dir().join(path).exists());
}

#[test]
fn r3_occupied_alias_explains_which_source_to_resolve() {
    let f = Fixture::new();
    f.configure("command='managed'");
    let original =
        json!({"mcpServers":{"demo":{"command":"first"},"alternate":{"command":"second"}}});
    f.seed(&original);
    for args in [
        &["sync", "--dry-run", "--collision", "demo=rename:alternate"][..],
        &["sync", "--collision", "demo=rename:alternate"],
    ] {
        let output = f.run(args, 2);
        assert!(output.contains("FIRST_SYNC_COLLISION alternate"));
        assert!(output.contains("--collision demo="));
        assert_eq!(f.document(), original);
    }
    f.run(&["sync", "--collision", "demo=exclude"], 0);
    f.run(&["status"], 0);
    assert_eq!(f.document(), original);
}

#[test]
fn r3_persisted_alias_collisions_link_safe_source_and_live_names() {
    for (source, alias) in [
        ("demo".to_owned(), "alternate".to_owned()),
        ("a".repeat(24), "b".repeat(24)),
    ] {
        let f = Fixture::new();
        f.run(&["init"], 0);
        fs::write(
            f.paths.config_dir().join("mcp.toml"),
            format!("schema_version=1\n[servers.{source}]\ncommand='managed'"),
        )
        .unwrap();
        f.run(
            &["sync", "--collision", &format!("{source}=rename:{alias}")],
            0,
        );
        let live = alias.to_ascii_uppercase();
        f.seed(&json!({"mcpServers":{(live.clone()):{"command":"external"}}}));
        let output = f.run(&["status", "--json"], 2);
        let status: Value = serde_json::from_str(&output).unwrap();
        let collision = &status["collisions"][0];
        let src = collision["source"].as_str().unwrap();
        let label = collision["live"].as_str().unwrap();
        assert_eq!(status["FIRST_SYNC_COLLISION"][0], label);
        assert_eq!(
            status["preview"]["mcpServers"][label]["command"],
            "external"
        );
        assert_ne!(src, label);
        for text in [f.run(&["status"], 2), f.run(&["sync"], 2)] {
            assert!(text.contains(&format!("FIRST_SYNC_COLLISION {label} (source {src})")));
            if source == "demo" {
                assert_eq!((src, label), ("demo", "ALTERNATE"));
            } else {
                assert!(src.starts_with("<REDACTED>#") && label.starts_with("<REDACTED>#"));
                for id in [&source, &alias, &live] {
                    assert!(!output.contains(id) && !text.contains(id));
                }
            }
        }
        f.run(&["sync", "--collision", &format!("{source}=exclude")], 0);
        f.run(&["status"], 0);
    }
}
