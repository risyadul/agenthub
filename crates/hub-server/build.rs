use std::{env, fs, io::Write, path::Path};

#[path = "src/ui_index.rs"]
mod ui_index;
use ui_index::{LEGACY_MESSAGE, MARKER};

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=ui-dist/index.html");
    println!("cargo:rerun-if-changed=src/ui_index.rs");
    let index = Path::new("ui-dist/index.html");
    if env::var("PROFILE").as_deref() == Ok("release") {
        if !ui_index::release_ready(index, cfg!(feature = "headless-no-ui"))? {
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
