use hub_core::{
    fs::{CasFileWriter, ProcessLock},
    Error, HostPaths,
};

pub fn run(paths: &HostPaths) -> Result<u8, Error> {
    let _lock = ProcessLock::lock(paths)?;
    paths.create_config_dir()?;
    for name in ["hub.toml", "mcp.toml"] {
        let path = paths.config_dir().join(name);
        if path.is_symlink() {
            return Err(Error::InvalidDestination);
        }
        if path.try_exists()? {
            if !path.is_file() {
                return Err(Error::InvalidDestination);
            }
            continue;
        }
        CasFileWriter::default().update(&path, |old| {
            if old.is_some() {
                return Err(Error::ConcurrentWrite);
            }
            Ok(b"schema_version = 1\n".to_vec())
        })?;
    }
    println!("Ready. Add servers to mcp.toml and run agenthub sync --dry-run.");
    Ok(0)
}
