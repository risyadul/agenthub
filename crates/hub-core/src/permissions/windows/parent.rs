use super::*;
use std::{
    ffi::OsString,
    path::{Component, PathBuf},
};

pub(crate) type FileId = (u32, u32, u32);

// ReplaceFileW takes paths. Keep *every* component open without write or
// delete sharing so ancestors cannot be renamed or retargeted underneath it.
pub(crate) struct Parent {
    path: PathBuf,
    pins: Vec<File>,
}

impl Parent {
    pub(crate) fn pin(path: &Path) -> Result<Self, Error> {
        if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(Error::InvalidDestination);
        }
        let mut pins = Vec::new();
        for entry in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            let dir = OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(entry)?;
            identity(&dir)?;
            pins.push(dir);
        }
        check_parent(pins.last().ok_or(Error::InvalidDestination)?)?;
        Ok(Self {
            path: path.into(),
            pins,
        })
    }

    pub(crate) fn dir(&self) -> &File {
        self.pins.last().unwrap()
    }

    pub(crate) fn verify(&self, path: &Path) -> Result<(), Error> {
        if identity(&open(path)?)? != identity(self.dir())? {
            return Err(Error::PathChanged);
        }
        check_parent(self.dir())
    }

    pub(crate) fn target(&self, name: &OsStr, restricted: bool) -> Result<File, Error> {
        open_target(&self.path.join(name), restricted)
    }

    pub(crate) fn skill_directory(&self, name: &OsStr) -> Result<(), Error> {
        with_descriptor(Kind::Directory.flags(), |sd, _| {
            relative(self.dir(), name, Request::Directory, Some(sd), || {
                Ok(Vec::new())
            })
            .map(drop)
        })
    }

    pub(crate) fn new_temp(&self, name: &OsStr) -> Result<File, Error> {
        with_descriptor(0, |sd, _| {
            relative(self.dir(), name, Request::Temp, Some(sd), || Ok(Vec::new()))
        })
    }

    pub(crate) fn install(
        &self,
        temp: &OsStr,
        name: &OsStr,
        exists: bool,
        direct_rename: bool,
        cleanup: &mut Option<File>,
    ) -> io::Result<()> {
        let (from, to) = (self.path.join(temp), self.path.join(name));
        if exists {
            if direct_rename {
                return match cleanup {
                    Some(handle) => self.rename_handle(handle, name),
                    None => std::fs::rename(from, to),
                };
            }
            // Only the preflighted merge path requires exclusive access.
            drop(cleanup.take());
            return replace_existing(&to, &from);
        }
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        let (src, dst) = (wide(&from), wide(&to));
        // SAFETY: live, terminated sibling paths. Zero flags refuses overwrite.
        unsafe { succeeded(MoveFileExW(src.as_ptr(), dst.as_ptr(), 0)) }
    }

    pub(crate) fn can_reopen_for_delete(
        &self,
        name: &OsStr,
        id: FileId,
        policy: &Access,
    ) -> Result<bool, Error> {
        let file = relative(self.dir(), name, Request::Remove, None, || Ok(Vec::new()))?;
        Ok(file_identity(&file)? == id && policy.still_matches(&file)?)
    }

    // Rename by the existing DELETE-capable handle. Reopening by name
    // after copying the target DACL could deny both rename and cleanup.
    fn rename_handle(&self, file: &File, name: &OsStr) -> io::Result<()> {
        use windows_sys::Wdk::Storage::FileSystem::{
            FileRenameInformationEx, NtSetInformationFile, FILE_RENAME_INFORMATION,
            FILE_RENAME_POSIX_SEMANTICS, FILE_RENAME_REPLACE_IF_EXISTS,
        };
        let units: Vec<_> = name.encode_wide().collect();
        let bytes = size_of_val(units.as_slice());
        let size = size_of::<FILE_RENAME_INFORMATION>() + bytes;
        let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
        let rename = storage.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
        let mut status = IO_STATUS_BLOCK::default();
        // SAFETY: the aligned buffer includes space for the complete
        // counted UTF-16 leaf. Both handles remain live until completion.
        unsafe {
            (*rename).Anonymous.Flags = FILE_RENAME_REPLACE_IF_EXISTS | FILE_RENAME_POSIX_SEMANTICS;
            (*rename).RootDirectory = self.dir().as_raw_handle();
            (*rename).FileNameLength = bytes as u32;
            std::ptr::copy_nonoverlapping(
                units.as_ptr(),
                addr_of_mut!((*rename).FileName).cast(),
                units.len(),
            );
            let result = NtSetInformationFile(
                file.as_raw_handle(),
                &mut status,
                rename.cast(),
                size as u32,
                FileRenameInformationEx,
            );
            if result != 0 {
                return Err(io::Error::from_raw_os_error(
                    RtlNtStatusToDosError(result) as i32
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn matches(&self, name: &OsStr, id: FileId) -> io::Result<bool> {
        // The temp creation handle includes DELETE. This metadata-only
        // observer must share that right without requesting it itself.
        match OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.path.join(name))
        {
            Ok(file) => Ok(file_identity(&file)? == id),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub(crate) fn remove(&self, name: &OsStr, id: FileId) -> io::Result<bool> {
        let file = match relative(self.dir(), name, Request::Remove, None, || Ok(Vec::new())) {
            Ok(file) => file,
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(io::Error::other(e)),
        };
        if file_identity(&file)? != id {
            return Ok(false);
        }
        delete_handle(&file)?;
        Ok(true)
    }

    pub(crate) fn names(&self) -> io::Result<Vec<OsString>> {
        std::fs::read_dir(&self.path)?
            .map(|entry| Ok(entry?.file_name()))
            .collect()
    }
}

pub(crate) fn delete_handle(file: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the disposition applies only to the verified open handle.
    unsafe {
        succeeded(SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&disposition).cast(),
            size_of_val(&disposition) as u32,
        ))?;
    }
    Ok(())
}
