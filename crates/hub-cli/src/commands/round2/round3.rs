use super::*;

fn toggle(codex: bool, field: bool, abort: bool) {
    let c = Case::new();
    if !field {
        for name in ["b", "c"] {
            let src = c.src.with_file_name(name);
            fs::create_dir(&src).unwrap();
            fs::write(src.join("SKILL.md"), "sample").unwrap();
        }
    }
    let (path, enabled, only) = if codex {
        (
            c.paths.codex_home().unwrap().join("config.toml"),
            "'claude','codex'",
            "'claude'",
        )
    } else {
        (
            c.paths.home().unwrap().join(".gemini/config/skills.json"),
            "'codex','antigravity'",
            "'codex'",
        )
    };
    let settings = |changed: bool| {
        let a = if changed { enabled } else { only };
        let third = if changed { only } else { enabled };
        c.config(&format!("enabled_harnesses=[{enabled}]\n[skills.a]\nharnesses=[{a}]\n[skills.b]\nharnesses=[{only}]\n[skills.c]\nharnesses=[{third}]"));
    };
    settings(false);
    c.sync();
    let raw = fs::read_to_string(&path).unwrap();
    let original = if codex {
        raw.replace(
            "[[skills.config]]\nname = \"b\"",
            "# retained note\n[[skills.config]]\nname = \"b\"",
        )
    } else if field {
        r#"{"exclude":["a"],"entries":{"custom":true}}"#.into()
    } else {
        raw.replace("\"a\",\"b\"", "\"a\",  \"b\"")
    };
    assert_ne!(original, raw);
    fs::write(&path, &original).unwrap();
    settings(true);
    if abort {
        skills::INTERRUPT_AFTER.set(Some(1));
        assert!(sync::run(&c.paths, false, vec![]).is_err());
        c.recover(false).unwrap();
    } else {
        c.sync();
        rollback::run(&c.paths, None, false, None).unwrap();
    }
    assert_eq!(fs::read_to_string(path).unwrap(), original);
    assert!(Store::open(&c.paths)
        .unwrap()
        .ledger
        .pending_skills
        .is_none());
    for file in fs::read_dir(c.paths.data_dir().join("backups")).unwrap() {
        let journal = fs::read_to_string(file.unwrap().path()).unwrap();
        assert!(!journal.contains("retained note") && !journal.contains("custom"));
    }
}
#[test]
fn r3_block_008_codex_abort() {
    toggle(true, false, true)
}
#[test]
fn r3_block_008_codex_rollback() {
    toggle(true, false, false)
}
#[test]
fn r3_block_008_json_abort() {
    toggle(false, false, true)
}
#[test]
fn r3_block_008_json_rollback() {
    toggle(false, false, false)
}
#[test]
fn r3_block_008_field_abort() {
    toggle(false, true, true)
}
#[test]
fn r3_block_008_field_rollback() {
    toggle(false, true, false)
}

fn created(point: &'static str, applied: bool) {
    let c = Case::new();
    let link = c.link(point != "link-root");
    skills::FAIL_AT.set(Some(point));
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| c.install(&link))).is_err());
    assert_eq!(skills::FAIL_AT.take(), None);
    c.recover(applied).unwrap();
    assert_eq!(c.live.exists(), applied);
    if applied {
        link.verify(&c.live).unwrap()
    }
    let ledger = Store::open(&c.paths).unwrap().ledger;
    assert!(ledger.pending_skills.is_none() && ledger.skill_artifact.is_none());
    clean(c.live.parent().unwrap());
}
#[test]
fn r3_block_009_link_apply() {
    created("link-root", true)
}
#[test]
fn r3_block_009_link_abort() {
    created("link-root", false)
}
#[test]
fn r3_block_009_copy_apply() {
    created("copy-root", true)
}
#[test]
fn r3_block_009_copy_abort() {
    created("copy-root", false)
}
#[test]
fn r3_block_009_dir_apply() {
    created("created-dir", true)
}
#[test]
fn r3_block_009_dir_abort() {
    created("created-dir", false)
}
#[test]
fn r3_block_009_file_apply() {
    created("created-file", true)
}
#[test]
fn r3_block_009_file_abort() {
    created("created-file", false)
}

fn generated(copy: bool) {
    let c = Case::new();
    let original = tree_hash(&c.src).unwrap();
    let live = c.paths.home().unwrap().join(".agents/skills/a");
    c.config("enabled_harnesses=['codex']\n[skills.a]\nmanual_only=true");
    skills::FORCE_COPY.set(copy);
    c.sync();
    let projected = tree_hash(&c.src).unwrap();
    assert_ne!(original, projected);
    assert_eq!(
        Store::open(&c.paths).unwrap().ledger.skills.links[&HarnessId::Codex]["a"].tier
            == Tier::ManagedCopy {
                hash: projected.clone()
            },
        copy
    );
    c.config("enabled_harnesses=['codex']");
    skills::FAIL_AT.set(Some("isolated"));
    assert!(sync::run(&c.paths, false, vec![]).is_err());
    c.recover(true).unwrap();
    assert!(!c.src.join("agents").exists());
    assert_eq!(tree_hash(&c.src).unwrap(), original);
    assert_eq!(
        tree_hash(&fs::canonicalize(&live).unwrap()).unwrap(),
        original
    );
    assert!(Store::open(&c.paths)
        .unwrap()
        .ledger
        .pending_skills
        .is_none());
    rollback::run(&c.paths, None, false, None).unwrap();
    assert_eq!(tree_hash(&c.src).unwrap(), projected);
    assert_eq!(
        tree_hash(&fs::canonicalize(live).unwrap()).unwrap(),
        projected
    );
    rollback::run(&c.paths, None, false, None).unwrap();
    assert_eq!(tree_hash(&c.src).unwrap(), original);
}
#[test]
fn r3_block_010_link() {
    generated(false)
}
#[test]
fn r3_block_010_copy() {
    generated(true)
}

#[test]
fn r3_block_009_empty_area_restart() {
    for applied in [false, true] {
        // Automatic cleanup requires a recorded identity. Round 4 covers
        // refusal at the earlier area-created boundary.
        created("area-bound", applied)
    }
}
#[test]
fn r3_block_009_save_failure_removes_new_object() {
    for (copy, point) in [
        (false, "root-save"),
        (true, "root-save"),
        (true, "child-save"),
    ] {
        let c = Case::new();
        let link = c.link(copy);
        skills::FAIL_AT.set(Some(point));
        assert!(c.install(&link).is_err());
        clean(c.live.parent().unwrap());
        c.recover(true).unwrap();
        link.verify(&c.live).unwrap();
        clean(c.live.parent().unwrap());
    }
}

#[test]
fn r3_block_009_replaced_empty_child_refuses_recovery() {
    let c = Case::new();
    let link = c.link(true);
    skills::FAIL_AT.set(Some("created-file"));
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| c.install(&link))).is_err());
    let file = sibling(c.live.parent().unwrap()).join("payload/SKILL.md");
    fs::write(&file, "later edit").unwrap();
    for applied in [false, true] {
        assert!(c.recover(applied).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"later edit");
    }
}
