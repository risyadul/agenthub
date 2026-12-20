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

#[derive(Debug)]
pub struct HostPaths {
    config_source: PathBuf,
    data_source: PathBuf,
    config: PathBuf,
    data: PathBuf,
    codex: PathBuf,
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
        let home = match env.platform {
            Platform::Windows => {
                absolute(&env.home).ok_or(Error::MissingDirectory("USERPROFILE"))?
            }
            _ => env.required(&env.home, Folder::UnixHome, "HOME")?,
        };
        let config_source = match env.platform {
            Platform::Linux => absolute(&env.xdg_config)
                .unwrap_or_else(|| home.join(".config"))
                .join("agenthub"),
            Platform::Mac => home.join(".config/agenthub"),
            Platform::Windows => env
                .required(&env.roaming, Folder::Roaming, "APPDATA")?
                .join("agenthub/config"),
        };
        let data_source = match (explicit, env.platform) {
            (Some(path), _) => path.to_owned(),
            (_, Platform::Linux) => absolute(&env.xdg_data)
                .unwrap_or_else(|| home.join(".local/share"))
                .join("agenthub"),
            (_, Platform::Mac) => home.join("Library/Application Support/agenthub"),
            (_, Platform::Windows) => env
                .required(&env.local, Folder::Local, "LOCALAPPDATA")?
                .join("agenthub"),
        };
        let (config, data) = checked_roots(&config_source, &data_source)?;
        if data.parent().is_none() || (data.try_exists()? && !data.is_dir()) {
            return Err(Error::InvalidDataDir);
        }
        Ok(Self {
            config_source,
            data_source,
            config,
            data,
            codex: absolute(&env.codex).unwrap_or_else(|| home.join(".codex")),
        })
    }

    pub fn config_dir(&self) -> &Path {
        &self.config
    }
    pub fn data_dir(&self) -> &Path {
        &self.data
    }
    pub fn codex_home(&self) -> &Path {
        &self.codex
    }

    fn recheck(&self) -> Result<(), Error> {
        let (config, data) = checked_roots(&self.config_source, &self.data_source)?;
        if data != self.data || config != self.config {
            return Err(Error::PathChanged);
        }
        Ok(())
    }

    pub fn create_data_dir(&self) -> Result<(), Error> {
        self.recheck()?;
        permissions::create_private_dir(&self.data)?;
        self.recheck()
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

fn checked_roots(config: &Path, data: &Path) -> Result<(PathBuf, PathBuf), Error> {
    let config = resolved(config, None)?;
    let data = resolved(data, Some(&config))?;
    Ok((config, data))
}

fn contains(root: &Path, path: &Path) -> bool {
    // Err on the side of refusing case aliases on macOS and Windows, even
    // when a particular volume supports case-sensitive names.
    if cfg!(any(windows, target_os = "macos")) {
        let mut candidate = path.components();
        root.components().all(|a| {
            candidate.next().is_some_and(|b| {
                a == b
                    || a.as_os_str().to_string_lossy().to_lowercase()
                        == b.as_os_str().to_string_lossy().to_lowercase()
            })
        })
    } else {
        path.starts_with(root)
    }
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
        if target.is_absolute() && contains(root, &resolved(&target, None)?) {
            return Err(Error::UnsafeDataDirOverlap);
        }
    }
    Err(error.into())
}

/// Follow links before processing '..'. After a missing component, continue
/// checking each prefix so '..' can return to a real (possibly linked) path.
fn resolved(path: &Path, forbidden: Option<&Path>) -> Result<PathBuf, Error> {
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
    if forbidden.is_some_and(|root| contains(root, &result)) {
        return Err(Error::UnsafeDataDirOverlap);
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
