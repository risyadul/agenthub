use std::process::Command;

#[test]
fn help_and_version_exit_successfully() {
    let home = tempfile::tempdir().unwrap();
    for (flag, expected) in [
        ("--help", "Usage: agenthub"),
        ("--version", concat!("agenthub ", env!("CARGO_PKG_VERSION"))),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_agenthub"))
            .current_dir(home.path())
            .env_clear()
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .arg(flag)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert!(String::from_utf8(output.stdout).unwrap().contains(expected));
    }
}
