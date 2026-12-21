//! All leaf names come from a single validated directory entry. Unix uses
//! *at calls. Windows Parent holds every ancestor without delete/write sharing.
use crate::{
    permissions::platform::{self, Parent},
    Error,
};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Kind {
    Directory,
    File,
    Link,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    pub(crate) kind: Kind,
    pub(super) id: platform::FileId,
}

pub(crate) struct Dir<'a> {
    pub pin: Parent,
    path: &'a Path,
}
pub(crate) fn leaf(p: &Path) -> Result<&OsStr, Error> {
    p.file_name().ok_or(Error::InvalidSkill)
}
pub(super) fn sibling() -> Result<OsString, Error> {
    Ok(format!(
        ".agenthub-skill-{:016x}",
        getrandom::u64().map_err(|_| Error::InvalidState)?
    )
    .into())
}
impl<'a> Dir<'a> {
    pub fn new(path: &'a Path) -> Result<Self, Error> {
        Ok(Self {
            pin: Parent::pin(path)?,
            path,
        })
    }
    pub fn parent(path: &'a Path) -> Result<Self, Error> {
        Self::new(path.parent().ok_or(Error::InvalidSkill)?)
    }
    pub fn verify(&self) -> Result<(), Error> {
        self.pin.verify(self.path)
    }
    pub fn identity(&self) -> Result<Entry, Error> {
        Ok(Entry {
            kind: Kind::Directory,
            id: platform::file_identity(self.pin.dir())?,
        })
    }
    pub fn publish_from(&self, source: &Dir, from: &OsStr, to: &OsStr) -> Result<(), Error> {
        self.verify()?;
        source.verify()?;
        #[cfg(unix)]
        rustix::fs::renameat_with(
            source.pin.dir(),
            from,
            self.pin.dir(),
            to,
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .map_err(io::Error::from)?;
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
            let wide = |path: PathBuf| {
                path.as_os_str()
                    .encode_wide()
                    .chain([0])
                    .collect::<Vec<_>>()
            };
            let src = wide(source.path.join(from));
            let dst = wide(self.path.join(to));
            // SAFETY: both buffers are terminated and both ancestor chains
            // remain pinned. Zero flags prohibit overwriting an existing name.
            if unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), 0) } == 0 {
                return Err(io::Error::last_os_error().into());
            }
        }
        Ok(())
    }
    pub fn names(&self) -> Result<Vec<OsString>, Error> {
        let mut names = self.pin.names()?;
        names.retain(|s| s != "." && s != "..");
        Ok(names)
    }
    #[cfg(unix)]
    pub fn entry(&self, name: &OsStr) -> Result<Entry, Error> {
        use rustix::fs::{statat, AtFlags, FileType};
        let stat =
            statat(self.pin.dir(), name, AtFlags::SYMLINK_NOFOLLOW).map_err(io::Error::from)?;
        let kind = match FileType::from_raw_mode(stat.st_mode) {
            FileType::Directory => Kind::Directory,
            FileType::RegularFile => Kind::File,
            FileType::Symlink => Kind::Link,
            _ => return Err(Error::InvalidSkill),
        };
        Ok(Entry {
            kind,
            id: (stat.st_dev as u64, stat.st_ino),
        })
    }
    #[cfg(windows)]
    pub fn entry(&self, name: &OsStr) -> Result<Entry, Error> {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::*;
        let file = std::fs::File::options()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(self.path.join(name))?;
        let mut data = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the opened, non-following handle and output buffer are live.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut data) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let kind = if data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            Kind::Link
        } else if data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
            Kind::Directory
        } else {
            Kind::File
        };
        if data.nFileIndexHigh == 0 && data.nFileIndexLow == 0 {
            return Err(Error::InvalidSkill);
        }
        Ok(Entry {
            kind,
            id: (
                data.dwVolumeSerialNumber,
                data.nFileIndexHigh,
                data.nFileIndexLow,
            ),
        })
    }
    pub fn check(&self, name: &OsStr, entry: Entry) -> Result<(), Error> {
        self.verify()?;
        if self.entry(name)? != entry {
            return Err(Error::PathChanged);
        }
        Ok(())
    }
    pub fn read(&self, name: &OsStr, entry: Entry) -> Result<Vec<u8>, Error> {
        self.read_bounded(name, entry, u64::MAX)
    }
    pub fn read_bounded(&self, name: &OsStr, entry: Entry, limit: u64) -> Result<Vec<u8>, Error> {
        let f = self.pin.target(name, false)?;
        if entry.kind != Kind::File || platform::file_identity(&f)? != entry.id {
            return Err(Error::PathChanged);
        }
        if limit != u64::MAX {
            // Do not import a hard link to another file, e.g. a store.
            platform::check_plugin_file(&f)?;
        }
        let mut bytes = Vec::new();
        f.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(Error::UnsupportedTargetShape);
        }
        self.check(name, entry)?;
        Ok(bytes)
    }
    pub fn mkdir(&self, name: &OsStr) -> Result<(), Error> {
        self.verify()?;
        #[cfg(unix)]
        rustix::fs::mkdirat(self.pin.dir(), name, rustix::fs::Mode::from_raw_mode(0o700))
            .map_err(io::Error::from)?;
        #[cfg(windows)]
        self.pin.skill_directory(name)?;
        self.verify()
    }
    pub fn symlink(&self, source: &Path, name: &OsStr) -> io::Result<()> {
        #[cfg(unix)]
        return Ok(rustix::fs::symlinkat(source, self.pin.dir(), name)?);
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(source, self.path.join(name))
    }
    pub fn read_link(&self, name: &OsStr) -> Result<PathBuf, Error> {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let bytes = rustix::fs::readlinkat(self.pin.dir(), name, Vec::new())
                .map_err(io::Error::from)?;
            Ok(OsString::from_vec(bytes.into_bytes()).into())
        }
        #[cfg(windows)]
        Ok(std::fs::read_link(self.path.join(name))?)
    }
    pub fn rename(&self, from: &OsStr, to: &OsStr) -> Result<(), Error> {
        #[cfg(unix)]
        self.pin.install(from, to, false, false)?;
        #[cfg(windows)]
        self.pin.install(from, to, false, false, &mut None)?;
        Ok(())
    }
    pub fn unlink(&self, name: &OsStr, entry: Entry) -> Result<(), Error> {
        self.check(name, entry)?;
        #[cfg(unix)]
        {
            use rustix::fs::{unlinkat, AtFlags};
            let flags = if entry.kind == Kind::Directory {
                AtFlags::REMOVEDIR
            } else {
                AtFlags::empty()
            };
            unlinkat(self.pin.dir(), name, flags).map_err(io::Error::from)?;
        }
        #[cfg(windows)]
        {
            if entry.kind == Kind::File {
                if !self.pin.remove(name, entry.id)? {
                    return Err(Error::PathChanged);
                }
            } else {
                use std::os::windows::ffi::OsStrExt;
                let wide: Vec<_> = self
                    .path
                    .join(name)
                    .as_os_str()
                    .encode_wide()
                    .chain([0])
                    .collect();
                // SAFETY: terminated path, ancestor pins stay live through removal.
                if unsafe {
                    windows_sys::Win32::Storage::FileSystem::RemoveDirectoryW(wide.as_ptr())
                } == 0
                {
                    return Err(io::Error::last_os_error().into());
                }
            }
        }
        self.verify()
    }
}
