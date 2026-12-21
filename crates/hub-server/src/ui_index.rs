use std::{fs, io, path::Path};

pub const MARKER: &str = "<!-- AGENTHUB_DEBUG_UI_STUB -->";
pub const LEGACY_MESSAGE: &str = "Debug build without dashboard.";

pub fn release_ready(index: &Path, headless: bool) -> io::Result<bool> {
    if headless {
        return Ok(true);
    }
    if !index.is_file() {
        return Ok(false);
    }
    let html = fs::read_to_string(index)?;
    Ok(!html.trim().is_empty() && !html.contains(MARKER) && !html.contains(LEGACY_MESSAGE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready(contents: Option<&str>, headless: bool) -> bool {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("index.html");
        if let Some(html) = contents {
            fs::write(&index, html).unwrap();
        }
        release_ready(&index, headless).unwrap()
    }

    #[test]
    fn reject_missing_index() {
        assert!(!ready(None, false));
    }

    #[test]
    fn reject_empty_index() {
        assert!(!ready(Some(""), false));
    }

    #[test]
    fn reject_whitespace_only_index() {
        assert!(!ready(Some(" \t\r\n"), false));
    }

    #[test]
    fn reject_legacy_stub_without_marker() {
        assert!(!ready(
            Some("<title>AgentHub</title>Debug build without dashboard.\n"),
            false
        ));
    }

    #[test]
    fn reject_marker_only_crlf_stub() {
        assert!(!ready(
            Some("\r\n<!-- AGENTHUB_DEBUG_UI_STUB -->\r\n"),
            false
        ));
    }

    #[test]
    fn accept_built_html() {
        assert!(ready(Some("<!doctype html><main>AgentHub</main>"), false));
    }

    #[test]
    fn headless_release_needs_no_ui() {
        assert!(ready(None, true));
        assert!(ready(Some(MARKER), true));
    }
}
