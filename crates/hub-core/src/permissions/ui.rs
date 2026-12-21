//! Private, handle-relative dashboard rendezvous. Keep both the directory
//! and the published file alive so neither identity can be recycled.
use super::platform;
use crate::{
    fs::{CasFileWriter, PermissionMode},
    Error, HostPaths,
};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

pub struct Runtime {
    parent: Arc<platform::Parent>,
    path: PathBuf,
    lock: File,
}

pub struct Published {
    parent: Arc<platform::Parent>,
    name: OsString,
    file: File,
}

impl Published {
    pub fn current(&self) -> Result<bool, Error> {
        Ok(self
            .parent
            .matches(&self.name, platform::file_identity(&self.file)?)?)
    }
}

impl Drop for Published {
    fn drop(&mut self) {
        if let Ok(id) = platform::file_identity(&self.file) {
            let _ = self.parent.remove(&self.name, id);
        }
    }
}

impl Runtime {
    pub fn open(paths: &HostPaths) -> Result<Self, Error> {
        let lock = paths.open_ui_lock()?;
        let path = paths.data_dir().join("run");
        let parent = Arc::new(platform::Parent::pin(&path)?);
        let runtime = Self { parent, path, lock };
        runtime.verify()?;
        Ok(runtime)
    }

    fn verify(&self) -> Result<(), Error> {
        self.parent.verify(&self.path)?;
        platform::verify_directory(self.parent.dir())?;
        if !self.parent.matches(
            "process.lock".as_ref(),
            platform::file_identity(&self.lock)?,
        )? {
            return Err(Error::PathChanged);
        }
        Ok(())
    }

    pub fn try_own(&self) -> Result<bool, Error> {
        self.verify()?;
        match self.lock.try_lock() {
            Ok(()) => Ok(true),
            Err(std::fs::TryLockError::WouldBlock) => Ok(false),
            Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
        }
    }

    pub fn names(&self) -> Result<Vec<OsString>, Error> {
        self.verify()?;
        Ok(self.parent.names()?)
    }

    fn leaf(name: &str) -> Result<(), Error> {
        if !name.starts_with("ui")
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
        {
            return Err(Error::InvalidDestination);
        }
        Ok(())
    }

    pub fn publish(&self, paths: &HostPaths, name: &str, bytes: &[u8]) -> Result<Published, Error> {
        Self::leaf(name)?;
        let relative = Path::new("run").join(name);
        let file = CasFileWriter::new(PermissionMode::EnforceRestricted)
            .apply(
                || {
                    self.verify()?;
                    let path = paths.runtime_destination(&relative)?;
                    if path != self.path.join(name) {
                        return Err(Error::PathChanged);
                    }
                    Ok(path)
                },
                Some(paths),
                |old| {
                    if name != "ui.json" && old.is_some() {
                        return Err(Error::ConcurrentWrite);
                    }
                    Ok(Some(bytes.to_vec()))
                },
                || {},
            )?
            .ok_or(Error::VerificationFailed)?;
        let published = Published {
            parent: self.parent.clone(),
            name: name.into(),
            file,
        };
        if !published.current()? {
            return Err(Error::PathChanged);
        }
        Ok(published)
    }

    /// Verify and read through the same handle. Only publishers own deletion.
    pub fn read(&self, name: &str) -> Result<Option<Vec<u8>>, Error> {
        Self::leaf(name)?;
        self.verify()?;
        let leaf = name.as_ref();
        let file = match self.parent.target(leaf, false) {
            Ok(f) => f,
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        platform::verify_private(&file)?;
        #[cfg(windows)]
        platform::check_single_stream(&file)?;
        let mut bytes = Vec::new();
        (&file).take(4097).read_to_end(&mut bytes)?;
        if bytes.len() > 4096 {
            return Err(Error::InvalidState);
        }
        platform::verify_private(&file)?;
        self.verify()?;
        let id = platform::file_identity(&file)?;
        if !self.parent.matches(leaf, id)? {
            return Err(Error::PathChanged);
        }
        Ok(Some(bytes))
    }
}
