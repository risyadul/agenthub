//! Offline diagnostics. Do not use Store::open or ProcessLock here, even for
//! reads. Both can initialize storage on a previously untouched machine.
use crate::{
    config::{effective_name, validate_id, Config, Kind, SecretUri},
    permissions::platform::{self, Parent},
    redact,
    state::{AppliedSnapshot, BackupSecretUri, HarnessId, Journal, Ledger, RuntimeSpec},
    Error, HostPaths,
};
use serde::{de, Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    env, fmt, fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
use toml_edit::{DocumentMut, Item, TableLike};

#[derive(Serialize)]
pub struct Diagnostic {
    pub code: &'static str,
    pub source: String,
    pub message: &'static str,
    pub hint: bool,
}

#[derive(Default, Serialize)]
pub struct Report {
    pub diagnostics: Vec<Diagnostic>,
}

impl Report {
    pub fn clean(&self) -> bool {
        self.diagnostics.iter().all(|d| d.hint)
    }

    // Sources are fixed labels, ordinal positions, redacted validated IDs
    // or syntactically validated env names. Never accept a path, config
    // value, parser error, command line or backup filename here.
    fn issue(&mut self, code: &'static str, source: &str, message: &'static str) {
        self.diagnostics.push(Diagnostic {
            code,
            source: source.into(),
            message,
            hint: false,
        });
    }

    fn hint(&mut self, code: &'static str, source: &str, message: &'static str) {
        self.diagnostics.push(Diagnostic {
            code,
            source: source.into(),
            message,
            hint: true,
        });
    }

    pub fn unsafe_paths() -> Self {
        let mut report = Self::default();
        report.issue(
            "unsafe_paths",
            "data directory",
            "Cannot resolve safe, disjoint config and data paths. Check for overlap or redirects.",
        );
        report
    }
}

#[derive(Default)]
struct Checks {
    report: Report,
    codex: BTreeSet<String>,
    secrets: BTreeSet<String>,
    variables: BTreeSet<String>,
}

pub fn inspect(paths: &HostPaths) -> Report {
    if paths.check_inspection_root().is_err() {
        return Report::unsafe_paths();
    }
    let mut checks = Checks::default();
    let hub = checks.config(paths, Kind::Hub, "hub.toml");
    if let Some(config) = checks.config(paths, Kind::Mcp, "mcp.toml") {
        checks.servers(config.document());
    }
    checks.storage(paths);
    for name in &checks.variables {
        if env::var(name).unwrap_or_default().is_empty() {
            checks.report.issue(
                "unresolved_env",
                name,
                "env:// variable is unset or empty. Set it in the harness launch environment.",
            );
        }
    }
    checks.skills(paths, hub.as_ref());
    checks.harnesses(paths);
    checks.report
}

// Pin every ancestor and open the leaf relative to it. Reject redirects,
// special files and hard links before reading even a single byte.
fn open(path: &Path) -> Result<fs::File, Error> {
    let dir = path.parent().ok_or(Error::InvalidDestination)?;
    let name = path.file_name().ok_or(Error::InvalidDestination)?;
    let parent = Parent::pin(dir)?;
    let file = parent.target(name, false)?;
    platform::check_plugin_file(&file)?;
    #[cfg(windows)]
    platform::check_single_stream(&file)?;
    parent.verify(dir)?;
    if !parent.matches(name, platform::file_identity(&file)?)? {
        return Err(Error::PathChanged);
    }
    Ok(file)
}

fn missing(error: &Error) -> bool {
    matches!(error, Error::Io(e) if e.kind() == io::ErrorKind::NotFound)
}

const SKILL_BYTES: u64 = 24_000;
const TEXT_BYTES: u64 = 4 * 1024 * 1024;
const PRIVATE_BYTES: u64 = 16 * 1024 * 1024;

// Limit the read itself, including growth after open. Detect overflow
// before decoding, since the extra byte may split a UTF-8 code point.
fn bounded_text(reader: impl Read, limit: u64) -> Result<String, Error> {
    let mut bytes = Vec::new();
    reader.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::from(io::ErrorKind::FileTooLarge).into());
    }
    String::from_utf8(bytes).map_err(|_| io::Error::from(io::ErrorKind::InvalidData).into())
}

fn overflow(error: &Error) -> bool {
    matches!(error, Error::Io(e) if e.kind() == io::ErrorKind::FileTooLarge)
}

fn read_text(path: &Path) -> Result<String, Error> {
    bounded_text(open(path)?, TEXT_BYTES)
}

fn data_file(paths: &HostPaths, name: &str) -> Result<fs::File, Error> {
    let file = open(&paths.runtime_destination(Path::new(name))?)?;
    platform::verify_private(&file)?;
    Ok(file)
}

fn data_json<T: de::DeserializeOwned>(paths: &HostPaths, name: &str) -> Result<T, Error> {
    let file = data_file(paths, name)?;
    let mut limited = file.take(PRIVATE_BYTES + 1);
    let parsed = serde_json::from_reader(io::BufReader::new(&mut limited));
    if limited.limit() == 0 {
        return Err(io::Error::from(io::ErrorKind::FileTooLarge).into());
    }
    parsed.map_err(|_| Error::InvalidState)
}

// Mirror hub-secrets' flat map schema without opening a writable store.
// Reject duplicate members and discard each value as soon as it is checked.
struct Keys(BTreeSet<String>);
impl<'de> Deserialize<'de> for Keys {
    fn deserialize<D: de::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = Keys;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a secret store")
            }
            fn visit_map<M: de::MapAccess<'de>>(self, mut map: M) -> Result<Keys, M::Error> {
                let mut keys = BTreeSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !valid_key(&key)
                        || !keys.insert(key)
                        || map.next_value::<String>()?.is_empty()
                    {
                        return Err(de::Error::custom("invalid secret store"));
                    }
                }
                Ok(Keys(keys))
            }
        }
        d.deserialize_map(Visitor)
    }
}

fn valid_key(key: &str) -> bool {
    if matches!(key.parse(), Ok(SecretUri::Secret { .. })) {
        return true;
    }
    let Some(path) = key.strip_prefix("secret://backup/") else {
        return false;
    };
    let parts = path.split('/').collect::<Vec<_>>();
    let [tx, harness, server, field] = parts.as_slice() else {
        return false;
    };
    [HarnessId::Claude, HarnessId::Codex, HarnessId::Antigravity]
        .into_iter()
        .any(|id| id.name() == *harness && BackupSecretUri::new(tx, id, server, field).is_ok())
}

impl Checks {
    fn reference(&mut self, uri: &SecretUri) {
        match uri {
            SecretUri::Env(name) => {
                self.variables.insert(name.clone());
            }
            SecretUri::Secret { server, key } => {
                self.secrets.insert(format!("secret://{server}/{key}"));
            }
        }
    }

    fn runtime_references(&mut self, spec: &RuntimeSpec) {
        for uri in spec.secret_env.values().chain(spec.secret_headers.values()) {
            self.reference(uri);
        }
    }

    fn storage(&mut self, paths: &HostPaths) {
        let dir = match Parent::pin(paths.data_dir()) {
            Ok(dir) if private_dir(dir.dir()) => dir,
            Err(e) if missing(&e) => {
                self.report.issue(
                    "data_missing",
                    "data directory",
                    "Private storage is missing. Run agenthub init.",
                );
                self.report
                    .issue("store_missing", "secrets.json", "Secret store is missing.");
                return;
            }
            _ => {
                self.report.issue(
                    "data_permissions",
                    "data directory",
                    "Require an owner-only 0700 directory or protected current-user DACL and safe ancestors.",
                );
                return;
            }
        };
        if paths.check_secret_paths().is_err() || dir.verify(paths.data_dir()).is_err() {
            self.report.issue(
                "unsafe_paths",
                "data directory",
                "Check secrets.json and applied-mcp.json for redirects or config overlap.",
            );
            return;
        }
        let keys = match data_json::<Keys>(paths, "secrets.json") {
            Ok(keys) => Some(keys.0),
            Err(e) => {
                let (code, message) = match e {
                    _ if missing(&e) => ("store_missing", "Secret store is missing."),
                    _ if overflow(&e) => (
                        "store_incomplete",
                        "Store exceeds the 16 MiB inspection limit. Cannot validate keys.",
                    ),
                    Error::InvalidState => (
                        "store_malformed",
                        "Expected unique secret URIs and non-empty string values in a JSON object.",
                    ),
                    _ => (
                        "store_permissions",
                        "Require a readable, unlinked 0600 file or protected current-user DACL.",
                    ),
                };
                self.report.issue(code, "secrets.json", message);
                None
            }
        };
        self.runtime(paths, keys.as_ref());
    }

    fn runtime(&mut self, paths: &HostPaths, keys: Option<&BTreeSet<String>>) {
        let ledger = match data_json::<Ledger>(paths, "state.json") {
            Ok(ledger) => ledger,
            Err(e) if missing(&e) => Ledger::default(),
            Err(_) => {
                self.report.issue(
                    "ledger_invalid",
                    "state.json",
                    "Cannot verify active rollback transactions.",
                );
                Ledger::default()
            }
        };
        for owner in ledger
            .targets
            .values()
            .filter(|o| o.harness == Some(HarnessId::Codex))
        {
            self.codex.extend(
                owner
                    .keys
                    .keys()
                    .filter(|id| validate_id(id).is_ok())
                    .cloned(),
            );
        }
        match data_json::<AppliedSnapshot>(paths, "applied-mcp.json") {
            Ok(snapshot) if snapshot.validate(paths).is_ok() => {
                let overlays = snapshot.harnesses.values().flat_map(|m| m.values());
                for spec in snapshot.servers.values().chain(overlays) {
                    self.runtime_references(spec);
                }
            }
            Err(e) if missing(&e) && !ledger.snapshot_required => (),
            _ => self.report.issue(
                "snapshot_invalid",
                "applied-mcp.json",
                "Cannot verify active runtime references. Check permissions, schema and recorded roots.",
            ),
        }
        self.journals(paths, &ledger, keys);
        if let Some(keys) = keys {
            // Never feed a whole URI to the URL redactor. Its authority
            // may itself be sensitive, even if it passes the ID grammar.
            for (index, _) in self.secrets.difference(keys).enumerate() {
                self.report.issue(
                    "secret_missing",
                    &format!("secret reference #{}", index + 1),
                    "A configured or rollback key is missing from secrets.json.",
                );
            }
        }
    }

    fn journals(&mut self, paths: &HostPaths, ledger: &Ledger, keys: Option<&BTreeSet<String>>) {
        let mut missing_backups = BTreeSet::new();
        for tx in ledger.active.iter().chain(
            ledger
                .pending
                .iter()
                .filter(|p| !p.rollback)
                .map(|p| &p.tx_id),
        ) {
            if validate_id(tx).is_err() {
                self.report.issue(
                    "journal_invalid",
                    "state.json",
                    "Invalid active transaction ID.",
                );
                continue;
            }
            let name = format!("backups/{tx}.journal.json");
            match data_json::<Journal>(paths, &name) {
                Ok(journal) if journal.tx_id == *tx && journal.validate().is_ok() => {
                    for spec in journal.runtime_before.values() {
                        self.runtime_references(spec);
                    }
                    for edit in journal.files.iter().flat_map(|f| f.edits.values()) {
                        for uri in &edit.secret_refs {
                            if keys.is_some_and(|set| !set.contains(uri.as_str())) {
                                missing_backups.insert(uri.as_str().to_owned());
                            }
                        }
                    }
                }
                _ => self.report.issue(
                    "journal_invalid",
                    "backups/*.journal.json",
                    "Cannot verify an active rollback journal. Check location, permissions and schema.",
                ),
            }
        }
        for index in 1..=missing_backups.len() {
            self.report.issue(
                "backup_key_missing",
                &format!("rollback reference #{index}"),
                "Missing rollback key in secrets.json.",
            );
        }
    }
}

#[cfg(unix)]
fn private_dir(dir: &fs::File) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions. Parent::pin also checks macOS ACLs.
    dir.metadata()
        .is_ok_and(|m| m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o7777 == 0o700)
}

#[cfg(windows)]
fn private_dir(dir: &fs::File) -> bool {
    use std::{
        mem::size_of,
        ptr::{addr_of_mut, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        Security::*,
        Storage::FileSystem::FILE_ALL_ACCESS,
        System::{
            SystemServices::ACCESS_ALLOWED_ACE_TYPE,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    };
    // The storage initializer's directory check is private to the creating
    // walk. Inspect the existing descriptor without entering that walk.
    let Ok(mut descriptor) = platform::security_descriptor(dir) else {
        return false;
    };
    let sd = descriptor.as_mut_ptr().cast();
    let bytes = size_of::<TOKEN_USER>() + SECURITY_MAX_SID_SIZE as usize;
    let mut user = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    let (mut token, mut owner, mut acl, mut raw) = (null_mut(), null_mut(), null_mut(), null_mut());
    let (mut written, mut defaulted, mut present, mut control, mut revision) = (0, 0, 0, 0, 0);
    // SAFETY: kernel-provided descriptors and token data stay aligned and
    // live until both SID comparisons finish. Check each output before use.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let ok = GetTokenInformation(
            token,
            TokenUser,
            user.as_mut_ptr().cast(),
            bytes as u32,
            &mut written,
        );
        CloseHandle(token);
        if ok == 0
            || GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) == 0
            || owner.is_null()
            || GetSecurityDescriptorControl(sd, &mut control, &mut revision) == 0
            || control & SE_DACL_PROTECTED == 0
            || GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted) == 0
            || present == 0
            || acl.is_null()
            || (*acl).AceCount != 1
            || GetAce(acl, 0, &mut raw) == 0
        {
            return false;
        }
        let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let ace = raw.cast::<ACCESS_ALLOWED_ACE>();
        EqualSid(owner, sid) != 0
            && (*ace).Header.AceType as u32 == ACCESS_ALLOWED_ACE_TYPE
            && (*ace).Header.AceFlags as u32 == (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE)
            && (*ace).Mask == FILE_ALL_ACCESS
            && EqualSid(addr_of_mut!((*ace).SidStart).cast(), sid) != 0
    }
}

impl Checks {
    fn config(&mut self, paths: &HostPaths, kind: Kind, name: &'static str) -> Option<Config> {
        let config = read_text(&paths.config_dir().join(name))
            .ok()
            .and_then(|raw| Config::parse(kind, &raw).ok());
        if config.is_none() {
            self.report.issue(
                "config_invalid",
                name,
                "Check that the configuration is readable, within 4 MiB and uses the v1 schema.",
            );
        }
        config
    }

    fn servers(&mut self, doc: &DocumentMut) {
        let Some(servers) = doc.get("servers").and_then(Item::as_table_like) else {
            return;
        };
        for (id, item) in servers.iter() {
            let Some(base) = item.as_table_like() else {
                continue;
            };
            let mut commands = BTreeSet::new();
            for harness in ["claude", "codex", "antigravity"] {
                let Ok(Some(name)) = effective_name(base, id, harness, doc) else {
                    continue;
                };
                let fields = item.get("harnesses").and_then(|v| v.get(harness));
                let get = |key: &str| fields.and_then(|t| t.get(key)).or_else(|| base.get(key));
                if get("enabled").and_then(Item::as_bool) == Some(false) {
                    continue;
                }
                if harness == "codex" {
                    self.codex.insert(name.to_owned());
                }
                for field in [
                    "secret_env",
                    "secret_headers",
                    "env",
                    "headers",
                    "http_headers",
                ] {
                    if let Some(map) = get(field).and_then(Item::as_table_like) {
                        for (_, value) in map.iter() {
                            if let Some(uri) = value.as_str().and_then(|s| s.parse().ok()) {
                                self.reference(&uri);
                            }
                        }
                    }
                }
                // Same precedence as hub-adapters Server::is_http.
                let transport = |table: &dyn TableLike| {
                    table
                        .get("transport")
                        .or_else(|| table.get("type"))
                        .and_then(Item::as_str)
                        .map(|value| value != "stdio")
                };
                let http = fields
                    .and_then(Item::as_table_like)
                    .and_then(transport)
                    .or_else(|| transport(base))
                    .unwrap_or_else(|| get("url").is_some());
                if !http {
                    let command = get("command").and_then(Item::as_str).unwrap_or_default();
                    let path = get("env")
                        .and_then(Item::as_table_like)
                        .and_then(|t| {
                            t.iter().find(|(k, _)| {
                                *k == "PATH" || cfg!(windows) && k.eq_ignore_ascii_case("PATH")
                            })
                        })
                        .and_then(|(_, v)| v.as_str());
                    let cwd = get("cwd").and_then(Item::as_str);
                    if commands.insert((command, path, cwd)) {
                        check_binary(&mut self.report, &redact::text(name), command, path, cwd);
                    }
                }
            }
        }
    }
}

#[cfg(unix)]
fn gui_dirs() -> Vec<PathBuf> {
    // Keep aligned with run-mcp's absolute PATH additions.
    ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"]
        .map(PathBuf::from)
        .into()
}

#[cfg(windows)]
fn gui_dirs() -> Vec<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::System::SystemInformation::{
        GetSystemDirectoryW, GetWindowsDirectoryW,
    };
    let mut dirs = Vec::new();
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            dirs.push(parent.into());
        }
    }
    for lookup in [GetSystemDirectoryW, GetWindowsDirectoryW] {
        let mut buf = vec![0u16; 32768];
        // SAFETY: buffer and length agree in UTF-16 units.
        let len = unsafe { lookup(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if len > 0 && len < buf.len() {
            dirs.push(OsString::from_wide(&buf[..len]).into());
        }
    }
    dirs
}

fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use rustix::fs::{accessat, Access, AtFlags, CWD};
        path.is_file() && accessat(CWD, path, Access::EXEC_OK, AtFlags::EACCESS).is_ok()
    }
    #[cfg(windows)]
    path.is_file()
}

fn check_binary(
    report: &mut Report,
    source: &str,
    command: &str,
    path: Option<&str>,
    cwd: Option<&str>,
) {
    let current = env::var_os("PATH").unwrap_or_default();
    let current = env::split_paths(&current).collect::<Vec<_>>();
    let mut gui = gui_dirs();
    if let Some(path) = path {
        if cfg!(unix) {
            gui.clear();
        }
        gui.extend(env::split_paths(path));
    }
    let name = Path::new(command);
    if name.is_relative() && name.parent().is_some_and(|p| !p.as_os_str().is_empty()) {
        report.hint(
            "relative_command",
            source,
            "Relative STDIO command. GUI working directories may differ.",
        );
    }
    let direct = name.parent() != Some(Path::new(""));
    let candidates = |dirs: &[PathBuf]| {
        if direct {
            return vec![Path::new(cwd.unwrap_or("")).join(name)];
        }
        dirs.iter()
            .filter(|d| d.is_absolute())
            .map(|d| d.join(name))
            .collect::<Vec<_>>()
    };
    let shell = candidates(&current);
    let launch = candidates(&gui);
    let found = |paths: &[PathBuf]| {
        paths.iter().any(|p| {
            if cfg!(windows) && name.extension().is_none() {
                executable(&p.with_extension("exe"))
            } else {
                executable(p)
            }
        })
    };
    let (here, normalized) = (found(&shell), found(&launch));
    // An explicit PATH replaces the inherited search path. A direct
    // command never enters the Windows wrapper fallback search.
    let available = normalized || (path.is_none() && here);
    let inherited = if path.is_none() {
        shell.as_slice()
    } else {
        &[]
    };
    if cfg!(windows)
        && (name
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("bat") || e.eq_ignore_ascii_case("cmd"))
            || !direct
                && name.extension().is_none()
                && !available
                && launch.iter().chain(inherited).any(|p| {
                    p.with_extension("cmd").is_file() || p.with_extension("bat").is_file()
                }))
    {
        report.issue(
            "batch_wrapper",
            source,
            "Windows requires a native executable. Replace .cmd or .bat with an executable such as node.exe and separate script arguments.",
        );
    } else if command.is_empty() || !available {
        report.issue(
            "binary_missing",
            source,
            "STDIO executable missing on the launch PATH. Check permissions and the configured PATH.",
        );
    } else if !normalized {
        report.hint(
            "shell_path_only",
            source,
            "STDIO executable relies on inherited PATH. GUI launches may omit shell paths. Prefer an absolute executable path.",
        );
    } else if !here {
        report.hint(
            "gui_path_only",
            source,
            "STDIO executable found on normalized launch PATH only. Direct launches may lack it on the current PATH.",
        );
    }
}

fn home_path(paths: &HostPaths, path: &Path) -> PathBuf {
    if let Ok(home) = paths.home() {
        if let (Ok(suffix), Ok(real)) = (path.strip_prefix(home), fs::canonicalize(home)) {
            return real.join(suffix);
        }
    }
    path.into()
}

// Backup parents can have permissive modes or extended ACLs (including
// a macOS home directory). Walk without following any links, even where
// we would refuse to pin a directory for a write.
#[cfg(unix)]
fn scan_dir(dir: &Path) -> Result<fs::File, Error> {
    use rustix::fs::{openat, Mode, OFlags};
    use std::path::Component;
    if !dir.is_absolute() {
        return Err(Error::InvalidDestination);
    }
    #[cfg(target_os = "linux")]
    let access = OFlags::PATH;
    #[cfg(not(target_os = "linux"))]
    let access = OFlags::RDONLY;
    let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | access;
    let mut handle = rustix::fs::open("/", flags, Mode::empty()).map_err(io::Error::from)?;
    for part in dir.components() {
        let name = match part {
            Component::RootDir => continue,
            Component::Normal(name) => name,
            _ => return Err(Error::InvalidDestination),
        };
        handle = openat(&handle, name, flags, Mode::empty()).map_err(io::Error::from)?;
    }
    Ok(handle.into())
}

#[cfg(unix)]
fn open_backup(path: &Path) -> Result<fs::File, Error> {
    use rustix::fs::{openat, Mode, OFlags};
    let dir = scan_dir(path.parent().ok_or(Error::InvalidDestination)?)?;
    let name = path.file_name().ok_or(Error::InvalidDestination)?;
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = fs::File::from(openat(&dir, name, flags, Mode::empty()).map_err(io::Error::from)?);
    if !file.metadata()?.is_file() {
        return Err(Error::InvalidDestination);
    }
    platform::check_plugin_file(&file)?;
    Ok(file)
}

#[cfg(windows)]
use open as open_backup;

fn entries(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    #[cfg(unix)]
    let names = {
        use rustix::fs::{openat, Dir, Mode, OFlags};
        use std::os::unix::ffi::OsStrExt;
        let pinned = scan_dir(dir)?;
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        let readable = openat(&pinned, ".", flags, Mode::empty()).map_err(io::Error::from)?;
        Dir::new(readable)
            .map_err(io::Error::from)?
            .map(|e| Ok(std::ffi::OsStr::from_bytes(e?.file_name().to_bytes()).to_owned()))
            .collect::<io::Result<Vec<_>>>()?
    };
    #[cfg(windows)]
    let names = Parent::pin(dir)?.names()?;
    let mut files = names
        .into_iter()
        .filter(|n| n != "." && n != "..")
        .map(|n| dir.join(n))
        .collect::<Vec<_>>();
    files.sort();
    Ok(files)
}

impl Checks {
    fn skills(&mut self, paths: &HostPaths, hub: Option<&Config>) {
        let mut roots = vec![("hub skills".to_owned(), paths.config_dir().join("skills"))];
        if let Ok(home) = paths.home() {
            for dir in [
                ".claude/skills",
                ".agents/skills",
                ".gemini/config/skills",
                ".gemini/antigravity/skills",
                ".gemini/skills",
                ".codex/skills",
            ] {
                roots.push((dir.into(), home_path(paths, &home.join(dir))));
            }
        }
        if let Ok(codex) = paths.codex_home() {
            let dir = home_path(paths, &codex.join("skills"));
            if !roots.iter().any(|(_, p)| *p == dir) {
                roots.push(("CODEX_HOME/skills".into(), dir));
            }
        }
        if let Some(sources) = hub.and_then(|h| {
            h.document()
                .get("skills")?
                .get("external_sources")?
                .as_array_of_tables()
        }) {
            for (i, source) in sources.iter().enumerate() {
                let label = format!("skills.external_sources #{}", i + 1);
                let path = source
                    .get("path")
                    .and_then(Item::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(|raw| {
                        if let (Some(suffix), Ok(home)) = (raw.strip_prefix("~/"), paths.home()) {
                            home.join(suffix)
                        } else {
                            paths.config_dir().join(raw)
                        }
                    });
                if let Some(dir) = path.filter(|p| p.is_dir() && !p.is_symlink()) {
                    roots.push((label, home_path(paths, &dir)));
                } else {
                    self.report.issue(
                        "skill_source",
                        &label,
                        "External skills directory is missing or invalid.",
                    );
                }
            }
        }
        // Each declared root is checked independently. A mounted skill
        // targeting another root is checked at its source, never recursively
        // followed into unrelated directories or a link cycle.
        for (label, root) in roots {
            let mut stack = vec![root];
            let mut ordinal = 0;
            while let Some(path) = stack.pop() {
                if path.is_symlink() {
                    if fs::metadata(&path).is_err() {
                        self.report.issue(
                            "skill_dangling",
                            &label,
                            "Broken or looping symlink in skill tree.",
                        );
                    }
                } else if path.is_dir() {
                    match entries(&path) {
                        Ok(files) => stack.extend(files.into_iter().rev()),
                        Err(_) => self.report.issue(
                            "skill_unreadable",
                            &label,
                            "Cannot inspect skill directory safely.",
                        ),
                    }
                } else if path.file_name().is_some_and(|n| n == "SKILL.md") && path.is_file() {
                    ordinal += 1;
                    let source = format!("{label} SKILL.md #{ordinal}");
                    match open(&path).and_then(|file| bounded_text(file, SKILL_BYTES)) {
                        Ok(text) if frontmatter(&text) => (),
                        Ok(_) => self.report.issue(
                            "skill_frontmatter",
                            &source,
                            "Provide non-empty top-level name and description in delimited YAML frontmatter for cross-harness use.",
                        ),
                        Err(e) if overflow(&e) => self.report.issue(
                            "skill_oversized",
                            &source,
                            "Exceeds the Antigravity preload cap of 24,000 bytes.",
                        ),
                        Err(_) => self.report.issue(
                            "skill_unreadable",
                            &source,
                            "Cannot safely read UTF-8 SKILL.md.",
                        ),
                    }
                }
            }
        }
    }
}

// Check required scalar fields only. Ignore nested metadata, comments
// and examples in the Markdown body. Accept folded/literal descriptions.
fn frontmatter(raw: &str) -> bool {
    let mut lines = raw.trim_start_matches('\u{feff}').lines().peekable();
    if lines.next().map(str::trim_end) != Some("---") {
        return false;
    }
    let mut found = BTreeSet::new();
    let mut block = None;
    while let Some(line) = lines.next() {
        if line.trim_end() == "---" {
            return found.len() == 2;
        }
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with(char::is_whitespace) {
            if let Some(field) = block.take() {
                found.insert(field);
            }
            continue;
        }
        block = None;
        let Some((field, value)) = line.split_once(':') else {
            continue;
        };
        if !value.is_empty() && !value.starts_with(char::is_whitespace) {
            continue;
        }
        let field = match field.trim() {
            "name" | "'name'" | "\"name\"" => "name",
            "description" | "'description'" | "\"description\"" => "description",
            _ => continue,
        };
        let value = value.trim();
        if value.starts_with(['|', '>']) {
            block = Some(field);
        } else if yaml_string(value, &mut lines) {
            found.insert(field);
        }
    }
    false
}

// Required fields support plain and quoted scalars plus the block
// forms handled above. Only plain scalars undergo YAML type resolution.
fn yaml_string(value: &str, lines: &mut std::iter::Peekable<std::str::Lines<'_>>) -> bool {
    use std::sync::LazyLock;
    static QUOTED: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"^("(?:[^"\\]|\\.)*"|'(?:[^']|'')*')(?:[ \t]+#.*)?$"#).unwrap()
    });
    if value.starts_with(['"', '\'']) {
        // Fold indented continuations before checking the closing quote.
        // Leave the next top-level field or header delimiter for the caller.
        let mut scalar = String::new();
        let mut part = value;
        while let Some(line) =
            lines.next_if(|line| line.is_empty() || line.starts_with([' ', '\t']))
        {
            // A final unpaired backslash in double quotes escapes the break.
            let backslashes = part.len() - part.trim_end_matches('\\').len();
            if value.starts_with('"') && backslashes % 2 == 1 {
                scalar.push_str(&part[..part.len() - 1]);
            } else {
                scalar.push_str(part);
                scalar.push(' ');
            }
            part = line.trim();
        }
        scalar.push_str(part);
        let Some(captures) = QUOTED.captures(scalar.trim_end()) else {
            return false;
        };
        let quoted = &captures[1];
        return if quoted.starts_with('"') {
            serde_json::from_str::<String>(quoted).is_ok_and(|s| !s.trim().is_empty())
        } else {
            !quoted[1..quoted.len() - 1].trim().is_empty()
        };
    }
    // Only a separated hash starts a comment in a plain scalar.
    let plain = value
        .match_indices('#')
        .map(|(index, _)| &value[..index])
        .find(|prefix| prefix.ends_with([' ', '\t']))
        .unwrap_or(value)
        .trim_end();
    static TYPED: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"(?x-u)^(?:~|null|Null|NULL|true|True|TRUE|false|False|FALSE|
            0o[0-7]+|0x[0-9a-fA-F]+|[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?|
            [+-]?\.(?:inf|Inf|INF)|\.(?:nan|NaN|NAN))$",
        )
        .unwrap()
    });
    !plain.is_empty()
        && !plain.starts_with(['#', '[', '{', '!', '&', '*'])
        && !TYPED.is_match(plain)
}

#[derive(Clone, Copy)]
enum Surface {
    Claude,
    ClaudeBackups,
    Codex,
    Gemini,
    Legacy,
}

impl Surface {
    fn backup(self, name: &str) -> Option<&'static str> {
        match self {
            Self::Claude if name == ".claude.json.backup" => Some("Claude .claude.json.backup"),
            Self::Claude if name.starts_with(".claude.json.bak") => {
                Some("Claude .claude.json.bak*")
            }
            Self::ClaudeBackups => Some("Claude .claude/backups/*"),
            Self::Codex if name.contains(".bak") => Some("Codex CODEX_HOME/*.bak*"),
            Self::Gemini if name.ends_with(".recovery") => Some("Antigravity config/*.recovery"),
            Self::Legacy if name.ends_with(".recovery") => Some("Antigravity legacy/*.recovery"),
            Self::Gemini if name.starts_with("mcp_config.json.bak") => {
                Some("Antigravity config/mcp_config.json.bak*")
            }
            Self::Legacy if name.contains(".bak") => Some("Antigravity legacy/*.bak*"),
            _ => None,
        }
    }
}

impl Checks {
    fn harnesses(&mut self, paths: &HostPaths) {
        use Surface::*;
        if let Ok(home) = paths.home() {
            let home = home_path(paths, home);
            for (surface, dir) in [
                (Claude, ""),
                (ClaudeBackups, ".claude/backups"),
                (Gemini, ".gemini/config"),
                (Legacy, ".gemini/antigravity"),
            ] {
                self.directory(paths, surface, &home.join(dir), dir);
            }
        } else {
            self.report.issue(
                "home_missing",
                "home",
                "Cannot inspect harness locations without a home directory.",
            );
        }
        if let Ok(codex) = paths.codex_home() {
            self.directory(paths, Codex, &home_path(paths, codex), "CODEX_HOME");
        }
    }

    fn directory(&mut self, paths: &HostPaths, surface: Surface, dir: &Path, label: &str) {
        let files = match entries(dir) {
            Ok(files) => files,
            Err(e) if missing(&e) => return,
            Err(_) => {
                self.report.issue(
                    "scan_skipped",
                    if label.is_empty() {
                        "Claude home"
                    } else {
                        label
                    },
                    "Unreadable or redirected harness directory. Check backups manually.",
                );
                return;
            }
        };
        let mut backup_index = 0;
        for path in files {
            let name = path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_ascii_lowercase();
            if matches!(surface, Surface::Legacy) && path.is_symlink() {
                let expected = dir.with_file_name("config").join(path.file_name().unwrap());
                let targets = (fs::canonicalize(&path), fs::canonicalize(&expected));
                if expected.is_symlink()
                    || dir.with_file_name("config").is_symlink()
                    || !matches!(targets, (Ok(a), Ok(b)) if a == b)
                {
                    self.report.issue(
                        "migration_link",
                        label,
                        "Broken or misdirected migration symlink. Verify the matching entry under .gemini/config.",
                    );
                }
            }
            if let Some(pattern) = surface.backup(&name) {
                backup_index += 1;
                self.backup(&path, &format!("{pattern} #{backup_index}"));
            }
            if matches!(surface, Surface::Codex)
                && (name == "config.toml" || name.ends_with(".config.toml"))
            {
                self.profile(paths, &path, name == "config.toml");
            }
        }
    }

    fn profile(&mut self, paths: &HostPaths, path: &Path, main: bool) {
        let doc = paths
            .harness_destination(path)
            .and_then(|p| read_text(&p))
            .ok()
            .and_then(|s| s.parse::<DocumentMut>().ok());
        let Some(doc) = doc else {
            self.report.issue(
                "profile_unreadable",
                "Codex",
                "Cannot inspect config.toml or a named profile. Check the file and 4 MiB limit.",
            );
            return;
        };
        let omitted = doc
            .get("features")
            .and_then(|f| f.get("omit_skill_descriptions"))
            .or_else(|| doc.get("omit_skill_descriptions"))
            .and_then(Item::as_bool);
        if omitted == Some(true) || main && omitted.is_none() {
            self.report.hint(
                "omit_skill_descriptions",
                "Codex",
                "Codex may omit descriptions from the prompt catalog. Set [features] omit_skill_descriptions = false to include them.",
            );
        }
        if !main {
            self.shadow(doc.as_table(), "linked_profile", "Codex *.config.toml");
        }
        if let Some(profiles) = doc.get("profiles").and_then(Item::as_table_like) {
            for (_, profile) in profiles.iter() {
                if let Some(table) = profile.as_table_like() {
                    if table
                        .get("features")
                        .and_then(|v| v.get("omit_skill_descriptions"))
                        .and_then(Item::as_bool)
                        == Some(true)
                    {
                        self.report.hint(
                            "omit_skill_descriptions",
                            "Codex [profiles.*]",
                            "A profile enables omit_skill_descriptions.",
                        );
                    }
                    self.shadow(table, "embedded_profile", "Codex [profiles.*]");
                }
            }
        }
    }

    fn shadow(&mut self, table: &dyn TableLike, code: &'static str, label: &str) {
        if let Some(servers) = table.get("mcp_servers").and_then(Item::as_table_like) {
            for id in self.codex.iter().filter(|id| servers.contains_key(id)) {
                self.report.issue(
                    code,
                    &format!("{label} {}", redact::text(id)),
                    "Profile shadows a managed server when selected. Check launch-time overrides separately.",
                );
            }
        }
    }

    fn backup(&mut self, path: &Path, label: &str) {
        let Ok(file) = open_backup(path) else {
            self.report.issue(
                "backup_skipped",
                label,
                "Unreadable, linked or non-regular backup. Inspect safely and rotate any keys ever stored in plaintext.",
            );
            return;
        };
        self.report.hint(
            "legacy_backup",
            label,
            "Review retained copies. Rotate any API keys or tokens ever stored in plaintext.",
        );
        #[cfg(unix)]
        let broad = {
            use std::os::unix::fs::PermissionsExt;
            file.metadata()
                .map_or(true, |m| m.permissions().mode() & 0o077 != 0)
        };
        #[cfg(windows)]
        let broad = platform::verify_private(&file).is_err();
        if broad {
            self.report.issue(
                "backup_permissions",
                label,
                "Restrict backup permissions to the current user.",
            );
        }
        match bounded_text(file,TEXT_BYTES) {
            Err(e) if overflow(&e) => self.report.issue(
                "backup_incomplete",
                label,
                "Backup exceeds 4 MiB. Scan incomplete. Inspect it manually and rotate any exposed keys and tokens.",
            ),
            Err(_) => self.report.issue(
                "backup_unreadable",
                label,
                "Cannot inspect this backup as UTF-8.",
            ),
            Ok(raw) if secret_pattern(&raw) => self.report.issue(
                "backup_secret",
                label,
                "Possible plaintext credentials. Rotate affected keys and tokens and secure or remove old copies.",
            ),
            Ok(_) => (),
        }
    }
}

fn secret_pattern(raw: &str) -> bool {
    use std::sync::LazyLock;
    static KEY: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"(?ix-u)(key|auth|token|secret|pass|password|passwd|pwd|authorization|
                cookie|credential|signature|bearer|env|headers?)["'\s]*[:=]"#,
        )
        .unwrap()
    });
    if KEY.is_match(raw) || redact::text(raw) != raw {
        return true;
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) {
        return redact::json(&value) != value;
    }
    raw.parse::<DocumentMut>()
        .is_ok_and(|doc| redact::toml(&doc).to_string().contains(redact::MASK))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doctor_r1_block_003_open_handle_growth_stops_after_one_extra_byte() {
        use std::io::Seek;
        let mut file = tempfile::tempfile().unwrap();
        file.set_len(SKILL_BYTES).unwrap();
        let mut reader = file.try_clone().unwrap();
        assert_eq!(
            bounded_text(&mut reader, SKILL_BYTES).unwrap().len(),
            SKILL_BYTES as usize
        );
        reader.rewind().unwrap();
        file.set_len(TEXT_BYTES + 100).unwrap();
        assert!(overflow(
            &bounded_text(&mut reader, SKILL_BYTES).unwrap_err()
        ));
        assert_eq!(reader.stream_position().unwrap(), SKILL_BYTES + 1);
        file.rewind().unwrap();
        assert!(overflow(&bounded_text(&mut file, TEXT_BYTES).unwrap_err()));
        assert_eq!(file.stream_position().unwrap(), TEXT_BYTES + 1);
    }

    #[test]
    fn backup_detector_covers_keys_args_urls_and_damaged_backups() {
        for raw in [
            r#"{"args":["--api-key","SYNTHETIC"]}"#,
            r#"{"url":"https://example.org/?query=SYNTHETIC"}"#,
            r#"headers = { X = "SYNTHETIC" }"#,
            r#"{"access_token":"SYNTHETIC"#,
            "password = 'SYNTHETIC'",
        ] {
            assert!(secret_pattern(raw));
        }
        assert!(!secret_pattern(
            r#"{"mcpServers":{"demo":{"command":"example"}}}"#
        ));
    }

    #[test]
    fn frontmatter_requires_both_nonempty_fields_within_the_header() {
        for text in [
            "name: demo\ndescription: example",
            "---\nname: demo\ndescription: example",
            "---\nname: ''\ndescription: example\n---",
            "---\nname: demo\ndescription: # empty\n---",
            "---\nname: demo\ndescription: |\n---",
            "---\nname: demo\n---\ndescription: example",
        ] {
            assert!(!frontmatter(text));
        }
        assert!(frontmatter(
            "---\nname: demo\ndescription: |\n  example\n---"
        ));
    }
}
