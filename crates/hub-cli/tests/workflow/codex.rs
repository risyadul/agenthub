use super::*;

const CODEX: &str = include_str!("../../../hub-adapters/tests/fixtures/codex/config.toml");
const PROFILE: &str = include_str!("../../../hub-adapters/tests/fixtures/codex/work.config.toml");

impl Fixture {
    fn codex(body: &str) -> Self {
        let mut f = Self::new();
        f.run(&["init"], 0);
        f.enable("['codex']");
        f.target = f.home.path().join("custom/config.toml");
        f.servers(body);
        f
    }
    fn enable(&self, harnesses: &str) {
        fs::write(
            self.paths.config_dir().join("hub.toml"),
            format!("schema_version=1\nenabled_harnesses={harnesses}"),
        )
        .unwrap();
    }
    fn servers(&self, body: &str) {
        fs::write(
            self.paths.config_dir().join("mcp.toml"),
            format!("schema_version=1\n{body}"),
        )
        .unwrap();
    }
    fn seed_codex(&self, raw: &str) {
        fs::create_dir_all(self.target.parent().unwrap()).unwrap();
        hub_core::fs::CasFileWriter::default()
            .update(&self.target, |_| Ok(raw.as_bytes().to_vec()))
            .unwrap();
    }
    fn toml(&self) -> String {
        fs::read_to_string(&self.target).unwrap()
    }
}

#[test]
fn codex_round_trip_preserves_comments_profiles_policies_and_live_toggles() {
    let body = "[servers.github]\ncommand='after'\nargs=['after']";
    let f = Fixture::codex(body);
    f.seed_codex(CODEX);
    let profile = f.target.with_file_name("work.config.toml");
    fs::write(&profile, PROFILE).unwrap();
    let sync = f.run(&["sync", "--collision", "github=takeover"], 0);
    assert!(sync.contains("Restart Codex CLI / Desktop session"));
    assert!(sync.contains("profile work shadows managed server github"));
    assert_private_file(&f.target).unwrap();
    assert_eq!(f.toml(), CODEX.replace("before", "after"));
    for toggle in ["false", "true", "false"] {
        let expected = CODEX.replace("before", "after").replace(
            "false    # user toggle",
            &format!("{toggle}    # user toggle"),
        );
        f.seed_codex(&expected);
        assert!(f
            .run(&["status"], 0)
            .contains("shadows managed server github"));
        f.run(&["sync", "--dry-run"], 0);
        f.run(&["sync"], 0);
        assert_eq!(f.toml(), expected);
        f.servers(&body.replace("after", "changed"));
        f.run(&["sync"], 0);
        assert_eq!(f.toml(), expected.replace("after", "changed"));
        f.run(&["rollback"], 0);
        assert_eq!(f.toml(), expected);
        f.servers(body);
    }
    f.run(&["rollback"], 0);
    assert_eq!(f.toml(), CODEX);
    assert_eq!(fs::read_to_string(profile).unwrap(), PROFILE);
    assert!(!f.home.path().join(".claude.json").exists());
    assert!(!f.home.path().join(".codex").exists());
    assert_private_file(&f.target).unwrap();
}

#[test]
fn codex_rejects_malformed_shapes_and_reserved_names_before_writes() {
    let f = Fixture::codex("[servers.linear]\ncommand='fixture'");
    f.enable("['claude','codex']");
    for raw in [
        "mcp_servers=[]",
        "mcp_servers='bad'",
        "[mcp_servers]\nlinear=1",
        "[[mcp_servers.linear]]",
        "[mcp_servers",
        "mcp_servers={linear=false}",
    ] {
        f.seed_codex(raw);
        assert!(f.run(&["sync"], 1).contains("UnsupportedTargetShape"));
        assert_eq!(f.toml(), raw);
        assert!(!f.home.path().join(".claude.json").exists());
    }
    f.enable("['codex']");
    f.seed_codex(CODEX);
    f.servers("[servers.NODE_REPL]\ncommand='fixture'");
    assert!(f.run(&["sync"], 2).contains("AppManaged"));
    f.run(&["sync", "--collision", "node_repl=takeover"], 1);
    assert_eq!(f.toml(), CODEX);
    assert!(!f.paths.data_dir().join("state.json").exists());
    assert!(!f.paths.data_dir().join("backups").exists());
}

#[test]
fn codex_redacts_before_preview_and_routes_transactions_by_harness() {
    let f = Fixture::codex("[servers.linear]\ncommand='fixture'\nenv={ KEY='SYNTHETIC_ENV' }");
    assert!(f.run(&["sync", "--dry-run"], 2).contains("<REDACTED>"));
    f.run(&["sync"], 1);
    assert!(!f.target.exists());
    f.enable("['claude','codex']");
    f.servers("[servers.linear]\nurl='https://example.invalid/mcp'\nauth='oauth'\nstartup_timeout_sec=12\ntool_timeout_sec=30");
    f.run(&["sync"], 0);
    assert_private_file(&f.target).unwrap();
    let toml = f.toml();
    for field in [
        "auth = \"oauth\"",
        "startup_timeout_sec = 12",
        "tool_timeout_sec = 30",
    ] {
        assert!(toml.contains(field), "{toml}");
    }
    assert!(!toml.contains("type"));
    let report: Value = serde_json::from_str(&f.run(&["status", "--json"], 0)).unwrap();
    assert_eq!(report["harnesses"].as_array().unwrap().len(), 2);
    f.enable("['claude']");
    f.run(&["rollback"], 0);
    assert!(f.toml().is_empty());
    let claude = f.home.path().join(".claude.json");
    assert!(fs::read_to_string(&claude).unwrap().contains("linear"));
    f.run(&["rollback"], 0);
    assert!(!fs::read_to_string(claude).unwrap().contains("linear"));
}

#[cfg(unix)]
#[test]
fn old_codex_warns_and_never_writes_unsupported_fields() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::codex("[servers.linear]\nurl='https://example.invalid/mcp'\nauth='oauth'");
    let bin = f.home.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let codex = bin.join("codex");
    fs::write(
        &codex,
        "#!/bin/sh\ntest \"$*\" = --version || exit 1\necho 'codex-cli 0.142.0'\n",
    )
    .unwrap();
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o700)).unwrap();
    let warning = f.run(&["sync"], 1);
    assert!(warning.contains("warning: codex version 0.142.0 is too old for auth"));
    assert!(!f.target.exists());
    assert!(!f.paths.data_dir().join("backups").exists());
}

#[test]
fn r1_block_003_exact_double_rollback() {
    for crlf in [false, true] {
        let f = Fixture::codex("[servers.github]\ncommand='new'\nargs=['one']\ncwd='example'");
        let initial = "# before
[mcp_servers.github] # header
command='old' # value
args=[
  # docs, with punctuation
  'one', # first
  'two', # second
] # end
tool_timeout_sec=15 # timeout
[features]
example=true
";
        let initial = if crlf {
            initial.trim_end().replace('\n', "\r\n")
        } else {
            initial.to_owned()
        };
        f.seed_codex(&initial);
        f.run(&["sync", "--collision", "github=takeover"], 0);
        let edited = f.toml();
        assert!(edited.contains("cwd = \"example\""));
        f.run(&["status"], 0);
        f.servers("");
        f.run(&["sync"], 0);
        let deleted = f.toml();
        for comment in [
            "# before",
            "# header",
            "# value",
            "# docs, with punctuation",
            "# first",
            "# second",
            "# end",
            "# timeout",
        ] {
            assert!(edited.contains(comment), "{edited}");
            assert!(deleted.contains(comment), "{deleted}");
        }
        f.run(&["rollback"], 0);
        assert_eq!(f.toml(), edited);
        f.run(&["rollback"], 0);
        assert_eq!(f.toml(), initial);
        for journal in fs::read_dir(f.paths.data_dir().join("backups")).unwrap() {
            let stored = fs::read_to_string(journal.unwrap().path()).unwrap();
            assert!(!stored.contains("#") && !stored.contains("features"));
        }
    }
}

#[test]
fn codex_does_not_discard_tool_policies_on_removal() {
    let f = Fixture::codex("[servers.github]\ncommand='new'");
    f.seed_codex(CODEX);
    f.run(&["sync", "--collision", "github=takeover"], 0);
    let before = f.toml();
    f.servers("");
    f.run(&["sync"], 1);
    assert_eq!(before, f.toml());
    f.run(&["rollback"], 0);
    assert!(f.toml().contains("approval_mode = \"prompt\""));
}

#[cfg(unix)]
#[test]
fn codex_rejects_a_config_link_to_a_profile_or_private_storage() {
    let f = Fixture::codex("[servers.github]\ncommand='new'");
    fs::create_dir_all(f.target.parent().unwrap()).unwrap();
    for file in [
        f.target.with_file_name("work.config.toml"),
        f.paths.data_dir().join("decoy.toml"),
    ] {
        fs::write(&file, PROFILE).unwrap();
        std::os::unix::fs::symlink(&file, &f.target).unwrap();
        f.run(&["sync", "--collision", "github=takeover"], 1);
        assert_eq!(fs::read_to_string(&file).unwrap(), PROFILE);
        fs::remove_file(&f.target).unwrap();
    }
}

#[test]
fn codex_collision_choice_only_applies_to_the_colliding_harness() {
    let f = Fixture::codex("[servers.github]\ncommand='new'");
    f.enable("['claude','codex']");
    f.seed_codex(CODEX);
    f.run(&["sync", "--collision", "github=rename:linear"], 0);
    assert!(f.toml().contains("[mcp_servers.linear]"));
    assert!(f.toml().starts_with(CODEX));
    let claude = fs::read_to_string(f.home.path().join(".claude.json")).unwrap();
    assert!(claude.contains("github"));
    assert!(!claude.contains("linear"));
    f.run(&["status"], 0);
}

#[test]
fn codex_empty_argument_list_can_grow_and_shrink() {
    let f = Fixture::codex("[servers.github]\ncommand='fixture'\nargs=['first','second']");
    let initial = "[mcp_servers.github]\ncommand='fixture'\nargs=[] # empty\n";
    f.seed_codex(initial);
    f.run(&["sync", "--collision", "github=takeover"], 0);
    f.run(&["status"], 0);
    assert!(f.toml().contains("second"));
    f.run(&["rollback"], 0);
    assert!(f.toml().contains("# empty"));
}

#[cfg(unix)]
#[test]
fn codex_preserves_existing_mode() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::codex("[servers.linear]\ncommand='fixture'");
    f.seed_codex(CODEX);
    fs::set_permissions(&f.target, fs::Permissions::from_mode(0o640)).unwrap();
    for command in ["sync", "rollback"] {
        f.run(&[command], 0);
        assert_eq!(
            fs::metadata(&f.target).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
    assert_eq!(f.toml(), CODEX);
}

fn no_writes(f: &Fixture, raw: &str) {
    assert_eq!(f.toml(), raw);
    assert!(!f.paths.data_dir().join("state.json").exists());
    assert!(!f.paths.data_dir().join("backups").exists());
    assert!(!f.home.path().join(".claude.json").exists());
}

fn inline_root(raw: &str) {
    let f = Fixture::codex("[servers.linear]\ncommand='fixture'");
    f.enable("['claude','codex']");
    f.seed_codex(raw);
    assert!(f.run(&["sync"], 1).contains("UnsupportedTargetShape"));
    no_writes(&f, raw);
}

#[test]
fn r1_block_001_empty_root() {
    inline_root("mcp_servers = {} # empty\n");
}

#[test]
fn r1_block_001_populated_root() {
    inline_root("mcp_servers = { github = { command = 'fixture' } }\n");
}

fn storage(f: &Fixture) -> (Vec<u8>, usize) {
    (
        fs::read(f.paths.data_dir().join("state.json")).unwrap(),
        fs::read_dir(f.paths.data_dir().join("backups"))
            .unwrap()
            .count(),
    )
}

fn commented_child(rollback: bool) {
    let f = Fixture::codex("[servers.github]\ncommand='fixture'\nargs=['one']");
    let raw = "[mcp_servers]\ngithub = { command = \"fixture\", args = [\n  \"one\", # SYNTHETIC deployment note\n] }\n";
    if rollback {
        f.run(&["sync"], 0);
        f.seed_codex(raw);
    } else {
        f.seed_codex(raw);
        f.run(&["sync", "--collision", "github=takeover"], 0);
        f.servers("");
    }
    let before = storage(&f);
    assert!(f
        .run(&[if rollback { "rollback" } else { "sync" }], 1)
        .contains("UnsupportedTargetShape"));
    assert_eq!(f.toml(), raw);
    assert_eq!(storage(&f), before);
}

#[test]
fn r1_block_002_inline_sync() {
    commented_child(false);
}

#[test]
fn r1_block_002_inline_rollback() {
    commented_child(true);
}

#[test]
fn r1_block_003_append_without_final_newline() {
    for raw in ["[features]\nexample=true", "[features]\r\nexample=true"] {
        let f = Fixture::codex("[servers.linear]\ncommand='fixture'");
        f.seed_codex(raw);
        f.run(&["sync"], 0);
        f.run(&["rollback"], 0);
        assert_eq!(f.toml(), raw);
    }
}

#[test]
fn r1_block_003_restore_literals_and_keep_newer_siblings() {
    let f = Fixture::codex("[servers.github]\ncommand='new'\nargs=['changed']");
    let raw = "model='SYNTHETIC sibling'\r\n[mcp_servers.github]\r\nenabled=false\r\ncommand  =  'old' # SYNTHETIC note\r\nargs = ['first',  'second']\r\n[features]\r\nexample=true";
    f.seed_codex(raw);
    f.run(&["sync", "--collision", "github=takeover"], 0);
    let change = |s: &str| {
        s.replace("false", "true")
            .replace("sibling", "edited sibling")
            .replace("example=true", "example=false")
    };
    f.seed_codex(&change(&f.toml()));
    f.run(&["rollback"], 0);
    assert_eq!(f.toml(), change(raw));
    f.check_storage();
}

#[cfg(unix)]
#[test]
fn r1_block_004_indirect_shared_profile() {
    use std::os::unix::fs::symlink;
    let f = Fixture::codex("[servers.linear]\ncommand='fixture'");
    f.seed_codex(PROFILE);
    let shared = f.target.with_file_name("shared.toml");
    fs::rename(&f.target, &shared).unwrap();
    symlink("shared.toml", f.target.with_file_name("work.config.toml")).unwrap();
    symlink("work.config.toml", &f.target).unwrap();
    f.run(&["sync"], 1);
    no_writes(&f, PROFILE);
    assert_eq!(fs::read_to_string(shared).unwrap(), PROFILE);
}

#[cfg(unix)]
#[test]
fn r1_block_004_profile_link_before_rollback() {
    let f = Fixture::codex("[servers.linear]\ncommand='fixture'");
    f.run(&["sync"], 0);
    let raw = f.toml();
    let before = storage(&f);
    std::os::unix::fs::symlink("config.toml", f.target.with_file_name("work.config.toml")).unwrap();
    f.run(&["rollback"], 1);
    assert_eq!(f.toml(), raw);
    assert_eq!(storage(&f), before);
}

#[test]
fn r1_block_005_embedded_final_alias() {
    let f = Fixture::codex("[servers.github]\ncommand='fixture'");
    let raw = "[profiles.work.mcp_servers.linear]\ncommand='SYNTHETIC override'\n[profiles.other.mcp_servers.github]\ncommand='SYNTHETIC unrelated'\n[mcp_servers.github]\ncommand='native'\n";
    f.seed_codex(raw);
    for args in [
        &["sync", "--collision", "github=rename:linear"][..],
        &["status"],
        &["sync"],
    ] {
        let out = f.run(args, 0);
        assert!(
            out.contains("profile work shadows managed server linear"),
            "{out}"
        );
        assert!(!out.contains("profile other"));
        assert!(f.toml().starts_with(raw));
    }
}

#[cfg(unix)]
#[test]
fn r1_block_005_linked_regular_profile() {
    use std::os::unix::fs::symlink;
    let f = Fixture::codex("[servers.github]\ncommand='fixture'");
    f.seed_codex("");
    let raw = "[mcp_servers.github]\ncommand='SYNTHETIC override'\n";
    let linked = f.target.with_file_name("extra.toml");
    fs::write(&linked, raw).unwrap();
    symlink(&linked, f.target.with_file_name("work.config.toml")).unwrap();
    fs::write(
        f.target.with_file_name("other.config.toml"),
        raw.replace("github", "linear"),
    )
    .unwrap();
    for command in ["sync", "status"] {
        let out = f.run(&[command], 0);
        assert!(
            out.contains("profile work shadows managed server github"),
            "{out}"
        );
        assert!(!out.contains("profile other"));
        assert_eq!(fs::read_to_string(&linked).unwrap(), raw);
    }
}

fn saved_choice(choice: &str) {
    let f = Fixture::codex("[servers.github]\ncommand='fixture'\nexclude=['codex']");
    f.enable("['claude','codex']");
    let claude = f.home.path().join(".claude.json");
    fs::write(&claude, r#"{"mcpServers":{"GiTHub":{"command":"native"}}}"#).unwrap();
    f.run(&["sync", "--collision", choice], 0);
    let previous = fs::read(&claude).unwrap();
    let ledger = || serde_json::from_slice::<Value>(&storage(&f).0).unwrap();
    let before = ledger()["targets"].clone();
    f.servers("[servers.github]\ncommand='fixture'");
    f.seed_codex("[mcp_servers.GITHUB]\ncommand='other'\n");
    f.run(&["sync", "--collision", "gItHub=takeover"], 0);
    assert_eq!(fs::read(&claude).unwrap(), previous);
    for (path, entry) in before.as_object().unwrap() {
        assert_eq!(&ledger()["targets"][path], entry);
    }
    assert!(f.toml().contains("fixture"));
    f.run(&["status"], 0);
}

#[test]
fn r1_warn_001_saved_rename() {
    saved_choice("github=rename:linear");
}

#[test]
fn r1_warn_001_saved_exclusion() {
    saved_choice("github=exclude");
}

#[test]
fn r1_warn_001_ambiguous() {
    let f = Fixture::codex("[servers.github]\ncommand='fixture'");
    f.enable("['claude','codex']");
    let claude = f.home.path().join(".claude.json");
    let raw = r#"{"mcpServers":{"GiTHub":{"command":"native"}}}"#;
    fs::write(&claude, raw).unwrap();
    f.seed_codex(PROFILE);
    f.run(&["sync", "--collision", "github=takeover"], 1);
    assert_eq!(fs::read_to_string(claude).unwrap(), raw);
    assert_eq!(f.toml(), PROFILE);
    assert!(!f.paths.data_dir().join("backups").exists());
}

#[test]
fn r1_warn_002_toggle_absence_and_deleted_server() {
    let f = Fixture::codex("[servers.github]\ncommand='fixture'");
    let raw = "[mcp_servers.github]\ncommand=\"old\"\nenabled=false\n";
    f.seed_codex(raw);
    f.run(&["sync", "--collision", "github=takeover"], 0);
    f.servers("");
    f.run(&["sync"], 0);
    f.run(&["rollback"], 0);
    assert!(f.toml().contains("false"));
    f.seed_codex("[mcp_servers.github]\ncommand=\"fixture\"\n");
    f.run(&["rollback"], 0);
    assert!(!f.toml().contains("enabled"));
}

#[test]
fn r1_block_003_live_field_coordinates_survive_inserted_lines_and_toggle_removal() {
    let f = Fixture::codex("[servers.github]\ncommand='new'\nargs=['one']");
    let raw = "[mcp_servers.github]\nenabled = false\ncommand = 'old'\nargs = ['one', 'two']\n";
    f.seed_codex(raw);
    f.run(&["sync", "--collision", "github=takeover"], 0);
    let edit = |s: &str| {
        format!(
            "# later comment\nmodel = 'example'\n{}",
            s.replace("enabled = false\n", "")
        )
    };
    f.seed_codex(&edit(&f.toml()));
    f.run(&["rollback"], 0);
    assert_eq!(f.toml(), edit(raw));
}

#[cfg(unix)]
#[test]
fn r1_block_004_dangling_profile_would_alias_new_config() {
    use std::os::unix::fs::symlink;
    let f = Fixture::codex("[servers.linear]\ncommand='fixture'");
    fs::create_dir_all(f.target.parent().unwrap()).unwrap();
    symlink("config.toml", f.target.with_file_name("alias.toml")).unwrap();
    symlink("alias.toml", f.target.with_file_name("work.config.toml")).unwrap();
    f.run(&["sync"], 1);
    assert!(!f.target.exists());
    assert!(!f.paths.data_dir().join("backups").exists());
}

#[cfg(unix)]
fn dangling_case_variant(indirect: bool) {
    use std::os::unix::fs::symlink;
    let f = Fixture::codex("[servers.github]\ncommand='fixture'");
    let home = f.target.parent().unwrap();
    fs::create_dir_all(home).unwrap();
    fs::write(home.join("probe"), "").unwrap();
    let folding = home.join("PROBE").try_exists().unwrap();
    eprintln!("case-folding directory = {folding}, indirect = {indirect}");
    let profile = home.join("work.config.toml");
    if indirect {
        symlink("CONFIG.TOML", home.join("link.toml")).unwrap();
        symlink("link.toml", &profile).unwrap();
    } else {
        symlink("CONFIG.TOML", &profile).unwrap();
    }
    if folding {
        f.run(&["sync"], 1);
        assert!(!f.target.exists());
        assert!(!f.paths.data_dir().join("state.json").exists());
        assert!(!f.paths.data_dir().join("backups").exists());
    } else {
        f.run(&["sync"], 0);
        assert!(f.toml().contains("[mcp_servers.github]"));
    }
    assert!(profile.is_symlink());
    assert!(!profile.exists());
}

#[cfg(unix)]
#[test]
fn r2_block_001_direct_case_variant() {
    dangling_case_variant(false);
}

#[cfg(unix)]
#[test]
fn r2_block_001_indirect_case_variant() {
    dangling_case_variant(true);
}

fn rollback_inline(toggle: &str) {
    for (before, after) in [
        (", enabled = false", toggle),
        (
            "enabled = false, ",
            if toggle.is_empty() {
                ""
            } else {
                "enabled = true, "
            },
        ),
    ] {
        let f = Fixture::codex("[servers.github]\ncommand='new'");
        let fields = if before.starts_with(',') {
            format!("command = 'old'{before}")
        } else {
            format!("{before}command = 'old'")
        };
        let raw = format!("# synthetic\n[mcp_servers]\ngithub = {{ {fields} }}");
        f.seed_codex(&raw);
        f.run(&["sync", "--collision", "github=takeover"], 0);
        let synced = f.toml();
        assert_eq!(synced, raw.replace("'old'", "\"new\""));
        f.seed_codex(&synced.replace(before, after));
        f.run(&["rollback"], 0);
        assert_eq!(f.toml(), raw.replace(before, after));
    }
}

#[test]
fn r2_warn_001_inline_toggle_removed() {
    rollback_inline("");
}

#[test]
fn r2_warn_001_inline_toggle_changed() {
    rollback_inline(", enabled = true");
}

fn rollback_after_append(suffix: &str) {
    for newline in ["\n", "\r\n"] {
        let f = Fixture::codex("[servers.github]\ncommand='fixture'");
        let initial = format!("[features]{newline}example=true");
        f.seed_codex(&initial);
        f.run(&["sync"], 0);
        let appended = suffix.replace('\n', newline);
        f.seed_codex(&format!("{}{appended}", f.toml()));
        f.run(&["rollback"], 0);
        assert_eq!(f.toml(), format!("{initial}{newline}{appended}"));
    }
}

#[test]
fn r2_warn_002_later_comment() {
    rollback_after_append(
        "# Synthetic comment much longer than the managed server block, written after sync.\n",
    );
}

#[test]
fn r2_warn_002_later_table() {
    rollback_after_append("[profiles.work]\nmodel='example' # synthetic");
}

#[test]
fn r2_warn_002_replay_rejects_interleaved_unmanaged_content() {
    let f =
        Fixture::codex("[servers.github]\ncommand='fixture'\n[servers.linear]\ncommand='other'");
    f.seed_codex("[features]\nexample=true");
    f.run(&["sync"], 0);
    let raw = f.toml().replace(
        "[mcp_servers.linear]",
        "[profiles.work]\nmodel='example'\n[mcp_servers.linear]",
    );
    f.seed_codex(&raw);
    let before = storage(&f);
    f.run(&["rollback"], 1);
    assert_eq!(f.toml(), raw);
    assert_eq!(storage(&f), before);
}

#[cfg(unix)]
#[test]
fn r2_block_001_same_name_in_distinct_directory_is_safe() {
    let f = Fixture::codex("[servers.github]\ncommand='fixture'");
    let parent = f.target.parent().unwrap();
    fs::create_dir_all(parent.join("other")).unwrap();
    let profile = parent.join("work.config.toml");
    std::os::unix::fs::symlink("other/config.toml", &profile).unwrap();
    let warning = f.run(&["sync"], 0);
    assert!(warning.contains("Cannot inspect Codex profile work"));
    assert!(f.target.is_file());
    assert!(!profile.exists());
    assert!(profile.is_symlink());
}

#[test]
fn warn_006_mixed_takeover_restores_codex_layout_without_credentials() {
    use hub_adapters::{CodexAdapter, HarnessAdapter};
    use hub_core::state::applied_snapshot::PLACEHOLDER;
    use hub_secrets::{FileSecretStore, SecretStore};

    let f = Fixture::codex(
        "[servers.first]\ncommand='new-first'\n[servers.second]\ncommand='new-second'",
    );
    let canary = format!("SYNTHETIC_{}", std::process::id());
    let second = "[mcp_servers.second]\ncommand  =  'old-second'\ntool_timeout_sec = 15  # timeout in seconds\n";
    let original = format!(
        "[mcp_servers.first]\ncommand = 'old-first'\nenv = {{ SAMPLE = '{canary}' }}\n\n{second}"
    );
    f.seed_codex(&original);
    f.run(
        &[
            "sync",
            "--collision",
            "first=takeover",
            "--collision",
            "second=takeover",
        ],
        0,
    );
    let synced = f.toml();
    assert!(!synced.contains(&canary));
    assert!(synced.contains("new-second") && !synced.contains("tool_timeout_sec"));
    f.check_storage();
    let state = ledger(&f);
    assert_eq!(state["active"].as_array().unwrap().len(), 1);
    let tx = state["active"][0].as_str().unwrap();
    let journal = f
        .paths
        .data_dir()
        .join("backups")
        .join(format!("{tx}.journal.json"));
    let record: Value = serde_json::from_slice(&fs::read(journal).unwrap()).unwrap();
    let patch = &record["files"][0];
    let first = &patch["edits"]["first"];
    assert_eq!(first["previous"]["env"]["SAMPLE"], PLACEHOLDER);
    let uri = first["secret_refs"][0].as_str().unwrap();
    assert_eq!(uri, format!("secret://backup/{tx}/codex/first/SAMPLE"));
    let backup = FileSecretStore::open(&f.paths).unwrap().get(uri).unwrap();
    assert!(backup.expose() == canary.as_bytes());

    f.run(&["rollback", "--tx", tx], 0);
    f.check_storage();
    let restored = f.toml();
    assert!(!restored.contains(&canary));
    let entries = CodexAdapter
        .read_entries(Some(restored.as_bytes()))
        .unwrap();
    assert_eq!(entries["first"]["env"]["SAMPLE"], PLACEHOLDER);
    assert_eq!(entries["first"]["command"], "old-first");
    let start = restored.find("[mcp_servers.second]").unwrap();
    assert_eq!(&restored[start..], second);
    assert!(!patch["codex_layout"]["edits"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn mixed_header_takeover_rechecks_layout_on_rollback() {
    let f = Fixture::codex(
        "[servers.remote]\nurl='https://example.invalid/mcp'\n[servers.stdio]\ncommand='changed'",
    );
    let canary = format!("SYNTHETIC_{}", std::process::id());
    f.seed_codex(&format!(
        "[mcp_servers.remote]\nurl='https://example.invalid/mcp'\nhttp_headers={{Sample='{canary}'}}\n[mcp_servers.stdio]\ncommand='prior'\n"
    ));
    f.run(
        &[
            "sync",
            "--collision",
            "remote=takeover",
            "--collision",
            "stdio=takeover",
        ],
        0,
    );
    let synced = f.toml();
    assert!(!synced.contains(&canary));
    // Identical semantics, but forward replay would overwrite the new quoting.
    let edited = synced.replace("\"changed\"", "'changed'");
    assert_ne!(edited, synced);
    f.seed_codex(&edited);
    let before = storage(&f);
    f.run(&["rollback"], 1);
    assert_eq!(storage(&f), before);
    assert_eq!(f.toml(), edited);
    f.seed_codex(&synced);
    f.run(&["rollback"], 0);
    let restored = f.toml();
    assert!(!restored.contains(&canary));
    assert!(restored.contains(hub_core::state::applied_snapshot::PLACEHOLDER));
    assert!(restored.ends_with("command='prior'\n"));
    f.check_storage();
}
