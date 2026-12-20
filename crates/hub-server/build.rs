use std::{env, fs, io::Write, path::Path};

const MARKER: &str = "<!-- AGENTHUB_DEBUG_UI_STUB -->";
const LEGACY_MESSAGE: &str = "Debug build without dashboard.";

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=ui-dist/index.html");
    let index = Path::new("ui-dist/index.html");
    if env::var("PROFILE").as_deref() == Ok("release") {
        if !cfg!(feature = "headless-no-ui")
            && (!index.is_file() || {
                let html = fs::read_to_string(index)?;
                html.trim().is_empty() || html.contains(MARKER) || html.contains(LEGACY_MESSAGE)
            })
        {
            panic!("Release requires a built ui-dist/index.html. Build the dashboard or enable headless-no-ui.");
        }
    } else if !index.try_exists()? {
        fs::create_dir_all("ui-dist")?;
        match fs::File::create_new(index) {
            Ok(mut file) => writeln!(
                file,
                "<!doctype html>{MARKER}<title>AgentHub</title>{LEGACY_MESSAGE}"
            )?,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && index.is_file() => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
