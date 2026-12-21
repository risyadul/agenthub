use crate::{security::random, App};
use hub_core::{permissions::ui::Published, Error};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(crate) struct Ticket {
    pub nonce: String,
    pub expires: Instant,
    _file: Option<Published>,
    _reply: Option<Published>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Launch {
    nonce: String,
    id: Option<String>,
}

pub(crate) fn issue(app: &App, open: bool) -> Result<Launch, Error> {
    issue_for(app, open, None)
}

pub(crate) fn issue_for(app: &App, open: bool, reply: Option<&str>) -> Result<Launch, Error> {
    let nonce = random::<16>()?;
    let id = open.then(random::<16>).transpose()?;
    let file = if let Some(id) = &id {
        let name = format!("ui-open-{id}.html");
        // The fragment never travels in the HTTP request, referrer or argv.
        let html = format!(
            r#"<!doctype html><meta name="referrer" content="no-referrer"><title>AgentHub</title><script>location.replace("http://127.0.0.1:{}/#nonce={nonce}")</script>"#,
            app.port
        );
        Some(app.runtime.publish(&app.paths, &name, html.as_bytes())?)
    } else {
        None
    };
    let launch = Launch {
        nonce: nonce.clone(),
        id,
    };
    let mut ticket = Ticket {
        nonce,
        expires: Instant::now() + Duration::from_secs(30),
        _file: file,
        _reply: None,
    };
    // Serialize publication with exchange so a fast reader cannot redeem
    // the returned nonce before it has been registered.
    let mut auth = app.auth.lock().unwrap();
    if let Some(name) = reply {
        ticket._reply = Some(app.runtime.publish(
            &app.paths,
            name,
            &serde_json::to_vec(&(name, app.port, &launch)).unwrap(),
        )?);
    }
    auth.life.opening(Instant::now());
    auth.pending.push(ticket);
    Ok(launch)
}

impl Launch {
    pub fn present(&self, run: &Path, port: u16, launcher: impl FnOnce(&str) -> bool) {
        println!("http://127.0.0.1:{port}/");
        if let Some(id) = &self.id {
            if id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
                if let Ok(url) = url::Url::from_file_path(run.join(format!("ui-open-{id}.html"))) {
                    if launcher(url.as_str()) {
                        return;
                    }
                }
            }
        }
        println!("One-time code (valid for 30 seconds): {}", self.nonce);
    }
}

fn lookup(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success() && !text.is_empty()).then_some(text)
}

#[cfg(target_os = "macos")]
fn default_browser() -> Option<String> {
    lookup(
        "/usr/bin/osascript",
        &[
            "-l",
            "JavaScript",
            "-e",
            r#"ObjC.import('AppKit'); $.NSWorkspace.sharedWorkspace.URLForApplicationToOpenURL($.NSURL.URLWithString('http://127.0.0.1')).path.js"#,
        ],
    )
}

#[cfg(windows)]
fn default_browser() -> Option<String> {
    lookup(
        "powershell.exe",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            r#"$id=(Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\http\UserChoice').ProgId
$line=(Get-Item "Registry::HKEY_CLASSES_ROOT\$id\shell\open\command").GetValue('')
if ($line -match '^"([^"]+\.exe)"|^([^"]+?\.exe) ') { $Matches[1] + $Matches[2] }"#,
        ],
    )
}

#[cfg(all(unix, not(target_os = "macos")))]
fn default_browser() -> Option<Command> {
    use std::{env, path::PathBuf};
    if env::var_os("DISPLAY").is_none() && env::var_os("WAYLAND_DISPLAY").is_none() {
        return None;
    }
    let desktop = lookup("xdg-settings", &["get", "default-web-browser"])?;
    if desktop.contains('/') || !desktop.ends_with(".desktop") {
        return None;
    }
    let home = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let dirs = env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    for dir in home.into_iter().chain(env::split_paths(&dirs)) {
        let path = dir.join("applications").join(&desktop);
        if path.is_file() {
            // Let GIO expand the selected browser's desktop entry, including
            // quoted arguments and Flatpak/Snap wrappers. Never use the HTML
            // file association or evaluate an Exec line with a shell.
            let mut command = Command::new("gio");
            command.arg("launch").arg(path);
            return Some(command);
        }
    }
    None
}

pub(crate) fn launch(app: Option<&str>, url: &str) -> bool {
    #[cfg(any(windows, target_os = "macos"))]
    let Some(browser) = app.map(str::to_owned).or_else(default_browser) else {
        return false;
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut open = Command::new("/usr/bin/open");
        open.arg("-a").arg(browser);
        open
    };
    #[cfg(windows)]
    let mut cmd = Command::new(browser);
    #[cfg(all(unix, not(target_os = "macos")))]
    let Some(mut cmd) = app.map(Command::new).or_else(default_browser) else {
        return false;
    };
    let Ok(mut child) = cmd
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    #[cfg(target_os = "macos")]
    {
        child.wait().is_ok_and(|s| s.success())
    }
    #[cfg(not(target_os = "macos"))]
    {
        #[cfg(unix)]
        if app.is_none() {
            return child.wait().is_ok_and(|s| s.success());
        }
        std::thread::spawn(move || child.wait());
        true
    }
}
