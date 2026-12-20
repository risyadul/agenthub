use super::*;
use hub_core::{
    skills::{
        self,
        linker::{Link, Tier},
        tree_hash::tree_hash,
    },
    state::{Journal, Retention},
    HostEnv,
};
use std::path::Path;

struct Case {
    _tmp: tempfile::TempDir,
    paths: HostPaths,
    src: PathBuf,
    live: PathBuf,
}
impl Case {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        }
        let paths = HostPaths::resolve(&HostEnv::isolated(tmp.path())).unwrap();
        init::run(&paths).unwrap();
        let src = paths.config_dir().join("skills/a");
        fs::create_dir_all(src.join("a")).unwrap();
        for key in ["SKILL.md", "z.txt", "a/file"] {
            fs::write(src.join(key), "sample\n").unwrap()
        }
        let live = fs::canonicalize(tmp.path())
            .unwrap()
            .join(".claude/skills/a");
        fs::create_dir_all(live.parent().unwrap()).unwrap();
        Self {
            _tmp: tmp,
            paths,
            src,
            live,
        }
    }
    fn config(&self, body: &str) {
        fs::write(
            self.paths.config_dir().join("hub.toml"),
            format!("schema_version=1\n{body}\n"),
        )
        .unwrap();
    }
    fn sync(&self) {
        sync::run(&self.paths, false, vec![]).unwrap();
    }
    fn pending(&self) -> String {
        Store::open(&self.paths)
            .unwrap()
            .ledger
            .pending_skills
            .unwrap()
            .tx_id
    }
    fn recover(&self, applied: bool) -> Result<u8, Error> {
        rollback::run(&self.paths, Some(self.pending()), false, Some(applied))
    }
    fn link(&self, copy: bool) -> Link {
        Link {
            source: self.src.clone(),
            tier: if copy {
                Tier::ManagedCopy {
                    hash: tree_hash(&self.src).unwrap(),
                }
            } else {
                skills::linker::probe(&self.src, self.live.parent().unwrap()).unwrap()
            },
        }
    }
    fn install(&self, link: &Link) -> Result<(), Error> {
        let mut store = Store::open(&self.paths)?;
        let mut after = skills::State::default();
        after
            .links
            .entry(HarnessId::Claude)
            .or_default()
            .insert("a".into(), link.clone());
        after
            .roots
            .insert(HarnessId::Claude, self.live.parent().unwrap().to_owned());
        let mut journal = Journal::new(vec![])?;
        journal.skills = Some(skills::Change {
            undo: Default::default(),
            before: skills::State::default(),
            after,
        });
        store.record(&journal)?;
        hub_adapters::skills::commit(&self.paths, &mut store, &journal, false)
    }
}
fn clean(dir: &Path) {
    for e in fs::read_dir(dir).unwrap() {
        assert!(!e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".agenthub-skill-"));
    }
}
fn first(copy: bool, applied: bool) {
    let c = Case::new();
    let link = c.link(copy);
    skills::FAIL_AT.set(Some("intent"));
    assert!(c.install(&link).is_err());
    assert!(!c.live.exists());
    link.install(&c.live).unwrap();
    let stamp = fs::symlink_metadata(&c.live).unwrap().modified().unwrap();
    let tx = c.pending();
    let outcome = c.recover(applied);
    link.verify(&c.live).unwrap();
    assert_eq!(
        fs::symlink_metadata(&c.live).unwrap().modified().unwrap(),
        stamp
    );
    assert!(outcome.is_err());
    assert_eq!(c.pending(), tx);
    assert!(Store::open(&c.paths).unwrap().ledger.skills.empty());
}
#[test]
fn r2_block_006_link_abort() {
    first(false, false)
}
#[test]
fn r2_block_006_link_apply() {
    first(false, true)
}
#[test]
fn r2_block_006_copy_abort() {
    first(true, false)
}
#[test]
fn r2_block_006_copy_apply() {
    first(true, true)
}

fn partial_delete(applied: bool) {
    let c = Case::new();
    let link = c.link(true);
    c.install(&link).unwrap();
    c.config("[skills.a]\nharnesses=[]");
    skills::FAIL_AT.set(Some("deleted"));
    assert!(sync::run(&c.paths, false, vec![]).is_err());
    assert!(!c.live.exists());
    #[cfg(unix)]
    {
        let nested = sibling(c.live.parent().unwrap()).join("a");
        mode(&nested, 0o555);
        assert!(c.recover(applied).is_err());
        assert!(!c.live.exists());
        mode(&nested, 0o700);
    }
    c.recover(applied).unwrap();
    if applied {
        rollback::run(&c.paths, None, false, None).unwrap();
    }
    link.verify(&c.live).unwrap();
    clean(c.live.parent().unwrap());
}
#[test]
fn r2_block_007_apply() {
    partial_delete(true)
}
#[test]
fn r2_block_007_abort() {
    partial_delete(false)
}

#[test]
fn r2_block_007_prune() {
    let c = Case::new();
    c.install(&c.link(true)).unwrap();
    c.config("[skills.a]\nharnesses=[]");
    c.sync();
    let prune = || {
        Store::open(&c.paths).unwrap().prune(
            Retention {
                count: 0,
                ..Default::default()
            },
            |_, _| Ok(()),
        )
    };
    skills::FAIL_AT.set(Some("deleted"));
    assert!(prune().is_err());
    let dir = c.paths.data_dir().join("backups");
    assert!(fs::read_dir(&dir).unwrap().all(|e| !e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with(".copy")));
    #[cfg(unix)]
    {
        let nested = sibling(&dir).join("a");
        mode(&nested, 0o555);
        assert!(prune().is_err());
        mode(&nested, 0o700);
    }
    prune().unwrap();
    assert!(fs::read_dir(&dir).unwrap().next().is_none());
}
#[test]
fn r2_warn_005_failed_stage() {
    let c = Case::new();
    let link = c.link(true);
    skills::FAIL_AT.set(Some("write"));
    assert!(c.install(&link).is_err());
    c.recover(true).unwrap();
    link.verify(&c.live).unwrap();
    clean(c.live.parent().unwrap());
}

#[test]
fn r2_warn_005_isolated_link() {
    let c = Case::new();
    c.install(&c.link(false)).unwrap();
    c.config("[skills.a]\nharnesses=[]");
    skills::FAIL_AT.set(Some("isolated"));
    assert!(sync::run(&c.paths, false, vec![]).is_err());
    c.recover(true).unwrap();
    c.sync();
    clean(c.live.parent().unwrap());
}

fn manifest(codex: bool, abort: bool) {
    toggle(codex, abort, false)
}
fn toggle(codex: bool, abort: bool, edited: bool) {
    let c = Case::new();
    let b = c.src.with_file_name("b");
    fs::create_dir(&b).unwrap();
    fs::write(b.join("SKILL.md"), "second").unwrap();
    let (path, raw, enabled, only) = if codex {
        (
            c.paths.codex_home().unwrap().join("config.toml"),
            "# keep\n[[skills.config]]\nname='local'\nenabled=false\n",
            "'claude','codex'",
            "'claude'",
        )
    } else {
        (
            c.paths.home().unwrap().join(".gemini/config/skills.json"),
            "{\"exclude\":[ \"l\\u006fcal\"  ], \"entries\":{}}",
            "'codex','antigravity'",
            "'codex'",
        )
    };
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, raw).unwrap();
    let settings = |a: &str| {
        c.config(&format!("enabled_harnesses=[{enabled}]\n[skills.a]\nharnesses=[{a}]\n[skills.b]\nharnesses=[{only}]"))
    };
    settings(only);
    c.sync();
    if edited {
        let text = fs::read_to_string(&path).unwrap();
        let changed = if codex {
            text.replace(
                "[[skills.config]]\nname = \"b\"",
                "# user note\n[[skills.config]]\nname = \"b\"",
            )
        } else {
            text.replace(",\"a\",\"b\"", ",  \"a\",\n  \"b\"")
        };
        assert_ne!(text, changed);
        fs::write(&path, changed).unwrap();
    }
    let original = fs::read(&path).unwrap();
    settings(enabled);
    if abort {
        skills::INTERRUPT_AFTER.set(Some(1));
        assert!(sync::run(&c.paths, false, vec![]).is_err());
        c.recover(false).unwrap();
    } else {
        c.sync();
        rollback::run(&c.paths, None, false, None).unwrap();
    }
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(Store::open(&c.paths)
        .unwrap()
        .ledger
        .pending_skills
        .is_none());
    if !edited {
        rollback::run(&c.paths, None, false, None).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), raw);
    }
}
#[test]
fn r2_block_008_codex_abort() {
    manifest(true, true)
}
#[test]
fn r2_block_008_codex_rollback() {
    manifest(true, false)
}
#[test]
fn r2_block_008_gemini_abort() {
    manifest(false, true)
}
#[test]
fn r2_block_008_gemini_rollback() {
    manifest(false, false)
}

fn sibling(dir: &Path) -> PathBuf {
    fs::read_dir(dir)
        .unwrap()
        .flatten()
        .find(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".agenthub-skill-")
        })
        .unwrap()
        .path()
}

#[test]
fn r2_block_006_owned_publication_boundaries() {
    for copy in [true, false] {
        for point in ["staged", "published"] {
            for applied in [true, false] {
                let c = Case::new();
                let link = c.link(copy);
                skills::FAIL_AT.set(Some(point));
                assert!(c.install(&link).is_err());
                assert_eq!(c.live.exists(), point == "published");
                c.recover(applied).unwrap();
                if applied {
                    link.verify(&c.live).unwrap();
                } else {
                    assert!(!c.live.exists());
                }
                assert!(Store::open(&c.paths)
                    .unwrap()
                    .ledger
                    .skill_artifact
                    .is_none());
                clean(c.live.parent().unwrap());
            }
        }
    }
}

#[test]
fn r2_warn_005_replaced_staging_directory_blocks_cleanup() {
    let c = Case::new();
    let link = c.link(true);
    skills::FAIL_AT.set(Some("staged"));
    assert!(c.install(&link).is_err());
    let stage = sibling(c.live.parent().unwrap());
    let saved = stage.with_file_name("moved");
    fs::rename(&stage, &saved).unwrap();
    link.install(&stage).unwrap();
    assert!(c.recover(false).is_err());
    link.verify(&stage).unwrap();
    fs::rename(&stage, stage.with_file_name("independent")).unwrap();
    fs::rename(saved, &stage).unwrap();
    c.recover(false).unwrap();
    clean(c.live.parent().unwrap());
}

#[cfg(unix)]
fn mode(path: &Path, bits: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(bits)).unwrap();
}

#[cfg(unix)]
#[test]
fn r2_block_007_nested_directory_preflight() {
    let c = Case::new();
    let link = c.link(true);
    c.install(&link).unwrap();
    c.config("[skills.a]\nharnesses=[]");
    mode(&c.live.join("a"), 0o555);
    assert!(sync::run(&c.paths, false, vec![]).is_err());
    mode(&c.live.join("a"), 0o700);
    link.verify(&c.live).unwrap();
    assert!(Store::open(&c.paths)
        .unwrap()
        .ledger
        .pending_skills
        .is_none());
    c.sync();
    assert!(!c.live.exists());
}

#[test]
fn r2_block_008_live_codex_comment() {
    toggle(true, true, true);
    toggle(true, false, true)
}
#[test]
fn r2_block_008_live_json_whitespace() {
    toggle(false, true, true);
    toggle(false, false, true)
}
mod round3;
mod round4;
