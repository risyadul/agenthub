use super::*;
use std::{collections::BTreeMap, io::Write, path::Path};

const LIMIT: usize = 8 * 1024 * 1024;

fn journal(f: &Fixture) -> PathBuf {
    let ledger = ledger(f);
    let tx = ledger["active"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .as_str()
        .unwrap();
    f.paths
        .data_dir()
        .join("backups")
        .join(format!("{tx}.journal.json"))
}

fn pad_journal(path: &Path, size: usize) {
    assert_private_file(path).unwrap();
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    let padding = size - file.metadata().unwrap().len() as usize;
    file.write_all(&vec![b' '; padding]).unwrap();
    assert_eq!(file.metadata().unwrap().len() as usize, size);
}

fn snapshot(f: &Fixture, targets: &[&Path]) -> BTreeMap<PathBuf, Vec<u8>> {
    let data = f.paths.data_dir();
    let mut files = BTreeMap::new();
    for path in targets
        .iter()
        .map(|p| p.to_path_buf())
        .chain([data.join("state.json")])
        .chain(
            fs::read_dir(data.join("backups"))
                .unwrap()
                .map(|entry| entry.unwrap().path()),
        )
    {
        files.insert(path.clone(), fs::read(path).unwrap());
    }
    files
}

fn assert_refusal(f: &Fixture, targets: &[&Path]) {
    let before = snapshot(f, targets);
    for args in [&["sync"][..], &["sync", "--dry-run"]] {
        let text = f.run(args, 1);
        assert!(text.contains("8 MiB"));
        let reported = text.contains("Applied transaction");
        let changed = snapshot(f, targets) != before;
        assert!(
            !reported && !changed,
            "{args:?} reported a transaction = {reported}, changed files = {changed}"
        );
    }
}

#[test]
fn block_007_oversized_retained_journal_prevents_bound_update() {
    let f = Fixture::new();
    f.configure("command='original'");
    f.run(&["sync"], 0);
    pad_journal(&journal(&f), LIMIT + 1);
    f.configure("command='updated'");
    assert_refusal(&f, &[&f.target]);
}

#[test]
fn block_007_oversized_second_proposal_prevents_both_updates() {
    let f = Fixture::new();
    f.configure("command='original'");
    fs::write(
        f.paths.config_dir().join("hub.toml"),
        "schema_version=1\nenabled_harnesses=['claude','antigravity']",
    )
    .unwrap();
    f.run(&["sync"], 0);
    let agy = f.home.path().join(".gemini/config/mcp_config.json");
    // A conclusive pre-install recovery must also wait for both size checks.
    {
        use hub_adapters::{ClaudeAdapter, HarnessAdapter};
        use hub_core::state::{Journal, Store};
        let mut store = Store::open(&f.paths).unwrap();
        let entries = ClaudeAdapter
            .read_entries(Some(&fs::read(&f.target).unwrap()))
            .unwrap();
        let plan = ClaudeAdapter
            .plan(
                f.target.clone(),
                &entries,
                &store.ledger.targets[&f.target],
                [("demo".into(), json!({"command":"earlier"}))].into(),
                &Default::default(),
            )
            .unwrap();
        let journal = Journal::new(vec![plan.patch]).unwrap();
        store.record(&journal).unwrap();
        store
            .begin(&journal.tx_id, false, &journal.files[0], &[])
            .unwrap();
    }
    f.configure(&format!(
        "command='updated'\n[servers.demo.harnesses.antigravity]\nargs=['{}']",
        ".".repeat(LIMIT)
    ));
    assert_refusal(&f, &[&f.target, &agy]);
}

#[test]
fn block_007_exact_limit_is_inclusive_for_existing_and_proposed_journals() {
    let f = Fixture::new();
    // Measure the actual path and platform-dependent JSON overhead using
    // the same single-argument create, then undo it before the boundary run.
    f.configure("command='fixture'\nargs=['.']");
    f.run(&["sync"], 0);
    let retained = journal(&f);
    let overhead = fs::metadata(&retained).unwrap().len() as usize - 1;
    f.run(&["rollback"], 0);
    pad_journal(&retained, LIMIT);
    f.configure(&format!(
        "command='fixture'\nargs=['{}']",
        ".".repeat(LIMIT - overhead)
    ));
    let before = snapshot(&f, &[&f.target]);
    f.run(&["sync", "--dry-run"], 2);
    assert!(snapshot(&f, &[&f.target]) == before);
    assert!(f.run(&["sync"], 0).contains("Applied transaction"));
    let proposed = journal(&f);
    assert_ne!(retained, proposed);
    for path in [retained, proposed] {
        assert_private_file(&path).unwrap();
        assert_eq!(fs::metadata(path).unwrap().len() as usize, LIMIT);
    }
    assert_eq!(
        f.document()["mcpServers"]["demo"]["args"][0]
            .as_str()
            .unwrap()
            .len(),
        LIMIT - overhead
    );
}
