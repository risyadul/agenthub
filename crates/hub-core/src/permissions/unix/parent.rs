//! All mutations are relative to a live directory handle. Rewalking the
//! canonical path is only for checking that it still selects the same object.
use super::*;
use rustix::fs::{self, AtFlags, Mode, OFlags, RenameFlags};
use std::{ffi::OsString, path::Component};

pub(crate) type FileId = (u64, u64);
pub(crate) struct Parent(File);

impl Parent {
    pub(crate) fn dir(&self) -> &File {
        &self.0
    }

    pub(crate) fn pin(path: &Path) -> Result<Self, Error> {
        let mut dir = open(Path::new("/"))?;
        if !path.is_absolute() {
            return Err(Error::InvalidDestination);
        }
        for part in path.components() {
            let name = match part {
                Component::RootDir => continue,
                Component::Normal(name) => name,
                _ => return Err(Error::InvalidDestination),
            };
            #[cfg(target_os = "linux")]
            let access = OFlags::PATH;
            #[cfg(not(target_os = "linux"))]
            let access = OFlags::RDONLY;
            let flags = access | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            dir = fs::openat(&dir, name, flags, Mode::empty())
                .map_err(io::Error::from)?
                .into();
            let meta = dir.metadata()?;
            // SAFETY: geteuid has no preconditions. A sticky ancestor such as
            // /tmp protects the next component, whose owner is checked too.
            if (meta.uid() != 0 && meta.uid() != unsafe { libc::geteuid() })
                || (meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0)
            {
                return Err(Error::InsecurePermissions);
            }
        }
        if dir.metadata()?.mode() & 0o022 != 0 {
            return Err(Error::InsecurePermissions);
        }
        #[cfg(target_os = "macos")]
        reject_extended_acl(&dir)?;
        Ok(Self(dir))
    }

    pub(crate) fn verify(&self, path: &Path) -> Result<(), Error> {
        if identity(&self.0)? != identity(&Self::pin(path)?.0)? {
            return Err(Error::PathChanged);
        }
        Ok(())
    }

    pub(crate) fn target(&self, name: &OsStr, _restricted: bool) -> Result<File, Error> {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file =
            File::from(fs::openat(&self.0, name, flags, Mode::empty()).map_err(io::Error::from)?);
        if !file.metadata()?.is_file() {
            return Err(Error::InvalidDestination);
        }
        Ok(file)
    }

    pub(crate) fn new_temp(&self, name: &OsStr) -> Result<File, Error> {
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        Ok(fs::openat(&self.0, name, flags, Mode::from_raw_mode(0o600))
            .map_err(io::Error::from)?
            .into())
    }

    pub(crate) fn install(
        &self,
        temp: &OsStr,
        name: &OsStr,
        exists: bool,
        _restricted: bool,
    ) -> io::Result<()> {
        if exists {
            fs::renameat(&self.0, temp, &self.0, name)?;
        } else {
            fs::renameat_with(&self.0, temp, &self.0, name, RenameFlags::NOREPLACE)?;
        }
        Ok(())
    }

    pub(crate) fn matches(&self, name: &OsStr, id: FileId) -> io::Result<bool> {
        let stat = match fs::statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW) {
            Err(rustix::io::Errno::NOENT) => return Ok(false),
            result => result?,
        };
        Ok(
            fs::FileType::from_raw_mode(stat.st_mode) == fs::FileType::RegularFile
                && (stat.st_dev as u64, stat.st_ino) == id,
        )
    }

    pub(crate) fn remove(&self, name: &OsStr, id: FileId) -> io::Result<bool> {
        if !self.matches(name, id)? {
            return Ok(false);
        }
        fs::unlinkat(&self.0, name, AtFlags::empty())?;
        Ok(true)
    }

    pub(crate) fn names(&self) -> io::Result<Vec<OsString>> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        let fd = fs::openat(&self.0, ".", flags, Mode::empty())?;
        let entries = fs::Dir::new(fd)?;
        entries
            .map(|item| Ok(OsStr::from_bytes(item?.file_name().to_bytes()).to_owned()))
            .collect()
    }
}
