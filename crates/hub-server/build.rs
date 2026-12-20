use std::{env, fs, io::Write, path::Path};

const STUB: &str = "<!doctype html><title>AgentHub</title>Debug build without dashboard.\n";

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=ui-dist/index.html");
    let index = Path::new("ui-dist/index.html");
    if env::var("PROFILE").as_deref() == Ok("release") {
        if !cfg!(feature = "headless-no-ui")
            && (!index.is_file() || fs::read(index)? == STUB.as_bytes())
        {
            panic!("Release requires a built ui-dist/index.html. Build the dashboard or enable headless-no-ui.");
        }
    } else if !index.try_exists()? {
        fs::create_dir_all("ui-dist")?;
        match fs::File::create_new(index) {
            Ok(mut file) => file.write_all(STUB.as_bytes())?,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && index.is_file() => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
