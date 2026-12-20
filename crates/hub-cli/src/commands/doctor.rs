use hub_core::{
    doctor::{inspect, Report},
    HostPaths,
};
use std::path::{Path, PathBuf};

// HostPaths canonicalizes both roots, including a link at the data leaf.
// Check the original leaf too, without rejecting system aliases such as /var.
fn requested_dir(_paths: &HostPaths) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let parent = _paths.home().ok()?.join("Library/Application Support");
    #[cfg(all(unix, not(target_os = "macos")))]
    let parent = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or(_paths.home().ok()?.join(".local/share"));
    #[cfg(windows)]
    let parent = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())?;
    Some(parent.join("agenthub"))
}

fn redirected(path: &Path) -> bool {
    #[cfg(unix)]
    {
        path.is_symlink()
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        path.symlink_metadata()
            .is_ok_and(|m| m.file_attributes() & REPARSE_POINT != 0)
    }
}

pub fn run(paths: Option<&HostPaths>, requested: Option<&Path>, json: bool) -> u8 {
    let report = paths
        .filter(|paths| {
            requested
                .map(Path::to_owned)
                .or_else(|| requested_dir(paths))
                .is_none_or(|path| !redirected(&path))
        })
        .map_or_else(Report::unsafe_paths, inspect);
    let clean = report.clean();
    if json {
        println!(
            "{}",
            serde_json::json!({"clean":clean,"diagnostics":report.diagnostics})
        );
    } else {
        for diagnostic in report.diagnostics {
            let level = if diagnostic.hint { "hint" } else { "warning" };
            println!(
                "{level} [{}] {} — {}",
                diagnostic.code, diagnostic.source, diagnostic.message
            );
        }
        if clean {
            println!("No problems found.");
        }
    }
    if clean {
        0
    } else {
        2
    }
}
