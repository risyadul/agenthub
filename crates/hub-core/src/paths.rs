use crate::{permissions, Error};
use std::{
    env, fs, io,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy)]
enum Platform {
    Linux,
    Mac,
    Windows,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Folder {
    UnixHome,
    Local,
    Roaming,
}

trait FolderResolver {
    fn lookup(&self, folder: Folder) -> Option<PathBuf>;
}

struct System;
struct Isolated;

impl FolderResolver for Isolated {
    fn lookup(&self, _: Folder) -> Option<PathBuf> {
        None
    }
}

/// An environment snapshot. Only the process constructor enables OS lookups.
pub struct HostEnv {
    platform: Platform,
    home: Option<PathBuf>,
    xdg_config: Option<PathBuf>,
    xdg_data: Option<PathBuf>,
    roaming: Option<PathBuf>,
    local: Option<PathBuf>,
    codex: Option<PathBuf>,
    resolver: Box<dyn FolderResolver>,
}

impl HostEnv {
    pub fn from_process() -> Self {
        let var = |key| env::var_os(key).map(PathBuf::from);
        Self {
            platform: Platform::current(),
            home: var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }),
            xdg_config: var("XDG_CONFIG_HOME"),
            xdg_data: var("XDG_DATA_HOME"),
            roaming: var("APPDATA"),
            local: var("LOCALAPPDATA"),
            codex: var("CODEX_HOME"),
            resolver: Box::new(System),
        }
    }

    pub fn isolated(temp_dir: &Path) -> Self {
        Self {
            platform: Platform::current(),
            home: Some(temp_dir.into()),
            xdg_config: None,
            xdg_data: None,
            roaming: Some(temp_dir.join("AppData/Roaming")),
            local: Some(temp_dir.join("AppData/Local")),
            codex: None,
            resolver: Box::new(Isolated),
        }
    }

    fn required(
        &self,
        value: &Option<PathBuf>,
        folder: Folder,
        name: &'static str,
    ) -> Result<PathBuf, Error> {
        absolute(value)
            .or_else(|| self.resolver.lookup(folder).filter(|p| p.is_absolute()))
            .ok_or(Error::MissingDirectory(name))
    }
}

impl Platform {
    fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Linux
        }
    }
}

fn absolute(value: &Option<PathBuf>) -> Option<PathBuf> {
    value.as_ref().filter(|p| p.is_absolute()).cloned()
}

#[derive(Debug, Clone)]
pub struct HostPaths {
    dashboard: bool,
    home: Option<PathBuf>,
    config_source: PathBuf,
    data_source: PathBuf,
    explicit_data: bool,
    config: PathBuf,
    data: PathBuf,
    codex: Option<PathBuf>,
}

impl HostPaths {
    pub fn resolve(env: &HostEnv) -> Result<Self, Error> {
        Self::build(env, None)
    }

    /// Resolve an explicit --data-dir independently of the default runtime location.
    pub fn with_data_dir(env: &HostEnv, path: &Path) -> Result<Self, Error> {
        if !path.is_absolute() {
            return Err(Error::InvalidDataDir);
        }
        Self::build(env, Some(path))
    }

    fn build(env: &HostEnv, explicit: Option<&Path>) -> Result<Self, Error> {
        let (config_source, data_source, home) = if matches!(env.platform, Platform::Windows) {
            let config = env
                .required(&env.roaming, Folder::Roaming, "APPDATA")?
                .join("agenthub/config");
            let data = match explicit {
                Some(path) => path.to_owned(),
                None => env
                    .required(&env.local, Folder::Local, "LOCALAPPDATA")?
                    .join("agenthub"),
            };
            (config, data, absolute(&env.home))
        } else {
            let home = env.required(&env.home, Folder::UnixHome, "HOME")?;
            let (config, data) = if matches!(env.platform, Platform::Linux) {
                (
                    absolute(&env.xdg_config).unwrap_or_else(|| home.join(".config")),
                    absolute(&env.xdg_data).unwrap_or_else(|| home.join(".local/share")),
                )
            } else {
                (
                    home.join(".config"),
                    home.join("Library/Application Support"),
                )
            };
            (
                config.join("agenthub"),
                explicit
                    .map(Path::to_owned)
                    .unwrap_or_else(|| data.join("agenthub")),
                Some(home),
            )
        };
        let (config, data) = checked_roots(&config_source, &data_source)?;
        if data.parent().is_none() || (data.try_exists()? && !data.is_dir()) {
            return Err(Error::InvalidDataDir);
        }
        Ok(Self {
            dashboard: false,
            config_source,
            data_source,
            explicit_data: explicit.is_some(),
            config,
            data,
            codex: absolute(&env.codex).or_else(|| home.as_ref().map(|h| h.join(".codex"))),
            home,
        })
    }

    pub fn home(&self) -> Result<&Path, Error> {
        self.home.as_deref().ok_or(Error::MissingDirectory("home"))
    }

    /// Keep CLI support for user-linked files. Dashboard writes only target
    /// the configured harness file, even during later CAS retries.
    pub fn for_dashboard(&self) -> Self {
        let mut scoped = self.clone();
        scoped.dashboard = true;
        scoped
    }

    fn check_dashboard_target(&self, path: &Path, target: &Path) -> Result<(), Error> {
        let home = self.home()?;
        let codex = self.codex_home()?;
        let expected = if path == codex.join("config.toml") {
            let root = if let Ok(rel) = codex.strip_prefix(home) {
                fs::canonicalize(home)?.join(rel)
            } else {
                resolved(codex, None)?
            };
            root.join("config.toml")
        } else if let Some(relative) = [".claude.json", ".gemini/config/mcp_config.json"]
            .into_iter()
            .find(|s| path == home.join(s))
        {
            fs::canonicalize(home)?.join(relative)
        } else {
            // Skill paths have their own direct-link and mount validation.
            // The legacy Antigravity path is checked by validate_links.
            return Ok(());
        };
        if target != expected {
            return Err(Error::InvalidDestination);
        }
        Ok(())
    }

    pub fn harness_destination(&self, path: &Path) -> Result<PathBuf, Error> {
        self.recheck()?;
        if !path.is_absolute() {
            return Err(Error::InvalidDestination);
        }
        let target = resolved(path, None)?;
        if self.dashboard {
            self.check_dashboard_target(path, &target)?;
        }
        // A harness symlink must not designate a file the stale sweep
        // could remove while this same session still plans against it.
        if target
            .file_name()
            .and_then(crate::fs::cas_writer::writer_pid)
            .is_some()
            || permissions::overlaps(&self.data, &target)?
            || permissions::overlaps(&self.config, &target)?
        {
            return Err(Error::InvalidDestination);
        }
        Ok(target)
    }

    /// A dangling link may become an alias on the first harness write.
    /// Compare its missing suffix against the resolved destination using
    /// the nearest existing directory's identity and lookup rules.
    pub fn missing_harness_alias(
        &self,
        link_target: &Path,
        destination: &Path,
    ) -> Result<bool, Error> {
        let missing = self.harness_destination(link_target)?;
        permissions::overlaps(&missing, destination)
    }

    /// Create a missing harness directory only at apply time. An existing
    /// harness home has its own permission policy and is left unchanged.
    pub fn create_harness_parent(&self, target: &Path) -> Result<(), Error> {
        let parent = target.parent().ok_or(Error::InvalidDestination)?;
        if !parent.try_exists()? {
            if self.harness_destination(target)? != target {
                return Err(Error::PathChanged);
            }
            let binding = permissions::ConfigBinding::pin(&self.data_source, &self.data)?;
            permissions::prepare_harness_parent(target, &binding, || {
                self.harness_destination(target)
            })?;
        }
        Ok(())
    }

    /// Preflight an editor save before asking for a credential. Do not create
    /// a directory or tighten the permissions of an existing one.
    pub fn check_config_dir(&self) -> Result<(), Error> {
        self.recheck()?;
        if self.config.try_exists()? {
            permissions::check_private_directory(
                permissions::platform::Parent::pin(&self.config)?.dir(),
            )?;
        }
        Ok(())
    }

    pub fn create_config_dir(&self) -> Result<(), Error> {
        self.recheck()?;
        let binding = permissions::ConfigBinding::pin(&self.data_source, &self.data)?;
        permissions::create_private_dir(&self.config, &binding)?;
        self.recheck()
    }

    pub(crate) fn create_backups(&self) -> Result<(), Error> {
        let binding = permissions::ConfigBinding::pin(&self.config_source, &self.config)?;
        let dir = self.destination(Path::new("backups"))?;
        if dir != self.data.join("backups") {
            return Err(Error::InvalidDestination);
        }
        permissions::create_private_dir(&dir, &binding)?;
        self.recheck()
    }

    pub fn config_dir(&self) -> &Path {
        &self.config
    }
    pub fn data_dir(&self) -> &Path {
        &self.data
    }
    pub fn codex_home(&self) -> Result<&Path, Error> {
        self.codex
            .as_deref()
            .ok_or(Error::MissingDirectory("USERPROFILE"))
    }

    fn recheck(&self) -> Result<(), Error> {
        let (config, data) = checked_roots(&self.config_source, &self.data_source)?;
        if data != self.data || config != self.config {
            return Err(Error::PathChanged);
        }
        Ok(())
    }

    /// Audit the original selection, including OS folder fallbacks, before
    /// doctor opens the canonical root. Check each component separately so
    /// a trailing slash or dot cannot hide a link from symlink_metadata.
    pub(crate) fn check_inspection_root(&self) -> Result<(), Error> {
        let mut prefix = PathBuf::new();
        for component in self.data_source.components() {
            prefix.push(component);
            match component {
                Component::ParentDir => return Err(Error::InvalidDataDir),
                Component::Normal(_) => (),
                _ => continue,
            }
            let meta = match fs::symlink_metadata(&prefix) {
                Ok(meta) => meta,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
                if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                    return Err(Error::InvalidDataDir);
                }
            }
            #[cfg(unix)]
            if meta.is_symlink() {
                // macOS exposes these system directories through aliases.
                #[cfg(target_os = "macos")]
                if matches!(prefix.to_str(), Some("/var" | "/tmp" | "/etc"))
                    && fs::canonicalize(&prefix)?
                        == Path::new("/private").join(prefix.strip_prefix("/").unwrap())
                {
                    continue;
                }
                return Err(Error::InvalidDataDir);
            }
        }
        self.recheck()
    }

    /// A lock verifier may run during preview. If the root disappeared
    /// after locking, never recreate any component on the way to the check.
    pub(crate) fn verify_data_dir(&self) -> Result<(), Error> {
        let binding = permissions::ConfigBinding::pin(&self.config_source, &self.config)?;
        self.recheck()?;
        permissions::private_dir(&self.data, &binding, false)?;
        self.recheck()
    }

    pub fn create_data_dir(&self) -> Result<(), Error> {
        let binding = permissions::ConfigBinding::pin(&self.config_source, &self.config)?;
        self.recheck()?;
        #[cfg(test)]
        tests::run_before_create();
        permissions::create_private_dir(&self.data, &binding)?;
        self.recheck()
    }

    /// Check both credential destinations before creating even the lock.
    /// Refuse dangling links as well as redirects to an existing target.
    pub fn check_secret_paths(&self) -> Result<(), Error> {
        for name in ["secrets.json", "applied-mcp.json"] {
            if fs::symlink_metadata(self.data.join(name)).is_ok_and(|m| m.is_symlink()) {
                return Err(Error::UnsafeDataDirOverlap);
            }
            self.runtime_destination(Path::new(name))
                .map_err(|error| match error {
                    Error::InvalidDestination => Error::UnsafeDataDirOverlap,
                    other => other,
                })?;
        }
        Ok(())
    }

    /// Launchers must use the exact canonical argument supplied at sync.
    pub fn check_launch_dir(&self) -> Result<(), Error> {
        if !self.explicit_data || !self.data.is_dir() || !same_root(&self.data_source, &self.data) {
            return Err(Error::InvalidDataDir);
        }
        self.check_secret_paths()
    }

    /// Apply the same root and destination guards to the recorded config
    /// as to the current launch environment. Never follow a changed root.
    pub(crate) fn check_recorded_config(&self, recorded: &Path) -> Result<(), Error> {
        self.check_launch_dir()?;
        if !recorded.is_absolute() {
            return Err(Error::InvalidState);
        }
        let (config, data) = checked_roots(recorded, &self.data)?;
        if !same_root(recorded, &config)
            || data != self.data
            || (config.try_exists()? && !config.is_dir())
        {
            return Err(Error::InvalidState);
        }
        for name in ["secrets.json", "applied-mcp.json"] {
            let path = data.join(name);
            if resolved(&path, Some(&config))? != path {
                return Err(Error::PathChanged);
            }
        }
        Ok(())
    }

    /// Pin the dashboard's private runtime directory and open its own
    /// instance lock. Holding this must never block sync or secret access.
    pub fn open_ui_lock(&self) -> Result<fs::File, Error> {
        self.create_data_dir()?;
        let relative = Path::new("run/process.lock");
        let path = self.data.join(relative);
        if self.destination(relative)? != path {
            return Err(Error::PathChanged);
        }
        let binding = permissions::ConfigBinding::pin(&self.config_source, &self.config)?;
        let lock = permissions::lock_file(&path, &binding)?;
        if self.destination(relative)? != path {
            return Err(Error::PathChanged);
        }
        Ok(lock)
    }

    pub(crate) fn open_lock(&self) -> Result<fs::File, Error> {
        let name = Path::new(crate::fs::lock::LOCK_NAME);
        let expected = self.data.join(name);
        let binding = permissions::ConfigBinding::pin(&self.config_source, &self.config)?;
        if self.destination(name)? != expected {
            return Err(Error::PathChanged);
        }
        self.create_data_dir()?;
        if self.destination(name)? != expected {
            return Err(Error::PathChanged);
        }
        let file = permissions::lock_file(&expected, &binding)?;
        if self.destination(name)? != expected {
            return Err(Error::PathChanged);
        }
        Ok(file)
    }

    /// Runtime writes must name a distinct entry. Harness link resolution
    /// is deliberately not available for data files.
    pub(crate) fn runtime_destination(&self, relative: &Path) -> Result<PathBuf, Error> {
        let path = self.destination(relative)?;
        if path != self.data.join(relative)
            || relative
                .file_name()
                .is_none_or(|n| n.eq_ignore_ascii_case(crate::fs::lock::LOCK_NAME))
        {
            return Err(Error::InvalidDestination);
        }
        match fs::symlink_metadata(&path) {
            Ok(meta) if !meta.is_file() => return Err(Error::InvalidDestination),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => (),
        }
        Ok(path)
    }

    pub(crate) fn reject_lock_alias(&self, file: &fs::File) -> Result<(), Error> {
        use permissions::platform::{file_identity, open_target};
        match open_target(&self.data.join(crate::fs::lock::LOCK_NAME), false) {
            Ok(lock) if file_identity(&lock)? == file_identity(file)? => {
                Err(Error::InvalidDestination)
            }
            Ok(_) => Ok(()),
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Validate before creating a lock, temporary file or final file. Before
    /// replacement, resolve again and require the same returned path.
    pub fn destination(&self, relative: &Path) -> Result<PathBuf, Error> {
        self.recheck()?;
        if relative
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(Error::InvalidDestination);
        }
        let path = resolved(&self.data.join(relative), Some(&self.config))?;
        if !path.starts_with(&self.data) || path == self.data {
            return Err(Error::InvalidDestination);
        }
        Ok(path)
    }
}

// Compare spellings, not components (which would erase "." and extra
// separators). Windows canonicalize adds a verbatim prefix to DOS paths.
pub(crate) fn same_root(input: &Path, canonical: &Path) -> bool {
    if input.as_os_str() == canonical.as_os_str() {
        return true;
    }
    #[cfg(windows)]
    if let (Some(input), Some(real)) = (input.to_str(), canonical.to_str()) {
        if let Some(unc) = real.strip_prefix(r"\\?\UNC\") {
            return input.strip_prefix(r"\\") == Some(unc);
        }
        return real.strip_prefix(r"\\?\") == Some(input);
    }
    false
}

fn checked_roots(config: &Path, data: &Path) -> Result<(PathBuf, PathBuf), Error> {
    let config = resolved(config, None)?;
    let data = resolved(data, Some(&config))?;
    Ok((config, data))
}

fn existing(path: &Path, forbidden: Option<&Path>) -> Result<PathBuf, Error> {
    let error = match fs::canonicalize(path) {
        Ok(real) => return Ok(real),
        Err(error) => error,
    };
    // A dangling link is never a usable missing leaf. If it names a new
    // file in config, report the overlap even though realpath failed.
    if let (Some(root), Some(parent), Ok(target)) = (forbidden, path.parent(), fs::read_link(path))
    {
        let target = parent.join(target);
        if target.is_absolute() && permissions::overlaps(root, &resolved(&target, None)?)? {
            return Err(Error::UnsafeDataDirOverlap);
        }
    }
    Err(error.into())
}

/// Follow links before processing '..'. After a missing component, continue
/// checking each prefix so '..' can return to a real (possibly linked) path.
pub(crate) fn resolved(path: &Path, forbidden: Option<&Path>) -> Result<PathBuf, Error> {
    debug_assert!(path.is_absolute());
    let mut result = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => (),
            Component::ParentDir => {
                result.pop();
            }
            Component::Prefix(_) => result.push(part),
            Component::RootDir => {
                result.push(part);
                result = fs::canonicalize(result)?;
            }
            Component::Normal(name) => {
                #[cfg(windows)]
                if name.to_string_lossy().ends_with([' ', '.'])
                    || name.to_string_lossy().contains(':')
                {
                    return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
                }
                result.push(name);
                match fs::symlink_metadata(&result) {
                    Ok(_) => result = existing(&result, forbidden)?,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                    Err(e) => return Err(e.into()),
                }
            }
        }
    }
    if let Some(root) = forbidden {
        if permissions::overlaps(root, &result)? {
            return Err(Error::UnsafeDataDirOverlap);
        }
    }
    Ok(result)
}

#[cfg(unix)]
impl FolderResolver for System {
    fn lookup(&self, folder: Folder) -> Option<PathBuf> {
        use std::{
            ffi::{CStr, OsStr},
            mem::MaybeUninit,
            os::unix::ffi::OsStrExt,
            ptr,
        };
        if !matches!(folder, Folder::UnixHome) {
            return None;
        }
        let mut buffer = vec![0u8; 1024];
        loop {
            let mut record = MaybeUninit::<libc::passwd>::uninit();
            let mut found = ptr::null_mut();
            // SAFETY: getpwuid_r fills record and stores its strings in buffer.
            // Copy pw_dir before the buffer is dropped or resized.
            unsafe {
                let rc = libc::getpwuid_r(
                    libc::geteuid(),
                    record.as_mut_ptr(),
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                    &mut found,
                );
                if rc == libc::ERANGE && buffer.len() < 1024 * 1024 {
                    buffer.resize(buffer.len() * 2, 0);
                    continue;
                }
                if rc != 0 || found.is_null() || (*found).pw_dir.is_null() {
                    return None;
                }
                return Some(OsStr::from_bytes(CStr::from_ptr((*found).pw_dir).to_bytes()).into());
            }
        }
    }
}

#[cfg(windows)]
impl FolderResolver for System {
    fn lookup(&self, folder: Folder) -> Option<PathBuf> {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr, slice};
        use windows_sys::Win32::{
            System::Com::CoTaskMemFree,
            UI::Shell::{FOLDERID_LocalAppData, FOLDERID_RoamingAppData, SHGetKnownFolderPath},
        };
        let id = match folder {
            Folder::UnixHome => return None,
            Folder::Local => FOLDERID_LocalAppData,
            Folder::Roaming => FOLDERID_RoamingAppData,
        };
        let mut raw = ptr::null_mut();
        // SAFETY: the shell returns a NUL-terminated allocation owned by us,
        // which must be released even when the lookup fails.
        unsafe {
            let hr = SHGetKnownFolderPath(&id, 0, ptr::null_mut(), &mut raw);
            let path = (hr >= 0 && !raw.is_null()).then(|| {
                let mut len = 0;
                while *raw.add(len) != 0 {
                    len += 1;
                }
                OsString::from_wide(slice::from_raw_parts(raw, len)).into()
            });
            CoTaskMemFree(raw.cast());
            path
        }
    }
}

#[cfg(test)]
mod tests;
