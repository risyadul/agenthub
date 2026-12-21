use crate::Error;
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::Path,
    ptr::{addr_of_mut, null, null_mut},
};
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            NtCreateFile, NtSetSecurityObject, FILE_CREATE, FILE_DIRECTORY_FILE,
            FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF, FILE_OPEN_REPARSE_POINT,
            FILE_SYNCHRONOUS_IO_NONALERT,
        },
    },
    Win32::{
        Foundation::{
            CloseHandle, RtlNtStatusToDosError, GENERIC_ALL, GENERIC_READ, GENERIC_WRITE,
            OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, UNICODE_STRING,
        },
        Security::*,
        Storage::FileSystem::*,
        System::{
            SystemServices::{
                ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE, FILE_CS_FLAG_CASE_SENSITIVE_DIR,
                SECURITY_DESCRIPTOR_REVISION,
            },
            Threading::{GetCurrentProcess, OpenProcessToken},
            IO::IO_STATUS_BLOCK,
        },
    },
};

#[derive(Clone, Copy)]
enum Kind {
    File,
    Directory,
}

impl Kind {
    fn flags(self) -> u32 {
        match self {
            Kind::Directory => OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE,
            Kind::File => 0,
        }
    }
}

fn info(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut data = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the borrowed handle and output structure are live throughout.
    unsafe {
        succeeded(GetFileInformationByHandle(file.as_raw_handle(), &mut data))?;
    }
    if data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(data)
}

pub(crate) fn file_identity(file: &File) -> io::Result<(u32, u32, u32)> {
    let data = info(file)?;
    if data.nFileIndexHigh == 0 && data.nFileIndexLow == 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok((
        data.dwVolumeSerialNumber,
        data.nFileIndexHigh,
        data.nFileIndexLow,
    ))
}

pub(super) fn identity(dir: &File) -> io::Result<(u32, u32, u32)> {
    let data = info(dir)?;
    if data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
        || (data.nFileIndexHigh == 0 && data.nFileIndexLow == 0)
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok((
        data.dwVolumeSerialNumber,
        data.nFileIndexHigh,
        data.nFileIndexLow,
    ))
}

pub(super) fn case_sensitive(dir: &File) -> bool {
    let mut flags = FILE_CASE_SENSITIVE_INFO::default();
    // SAFETY: the supplied class, buffer type and byte count agree.
    unsafe {
        GetFileInformationByHandleEx(
            dir.as_raw_handle(),
            FileCaseSensitiveInfo,
            addr_of_mut!(flags).cast(),
            size_of_val(&flags) as u32,
        ) != 0
            && flags.Flags & FILE_CS_FLAG_CASE_SENSITIVE_DIR != 0
    }
}

pub(super) fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

#[derive(Clone, Copy)]
enum Request {
    Directory,
    Lock,
    Temp,
    Remove,
}

// Use a single relative NT name. Opening never follows a reparse point,
// creating never opens an existing entry, and neither shares delete access.
fn relative(
    parent: &File,
    name: &OsStr,
    request: Request,
    descriptor: Option<&SECURITY_DESCRIPTOR>,
    before_call: impl FnOnce() -> Result<Vec<File>, Error>,
) -> Result<File, Error> {
    let mut units: Vec<_> = name.encode_wide().collect();
    if units.iter().any(|u| matches!(*u, 0 | 47 | 92 | 58)) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
    }
    let bytes =
        u16::try_from(units.len() * 2).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let string = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: units.as_mut_ptr(),
    };
    let attrs = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &string,
        Attributes: OBJ_DONT_REPARSE
            | if case_sensitive(parent) {
                0
            } else {
                OBJ_CASE_INSENSITIVE
            },
        SecurityDescriptor: descriptor.map_or(null(), std::ptr::from_ref),
        ..Default::default()
    };
    let (how, options, access) = match request {
        Request::Directory if descriptor.is_some() => (FILE_CREATE, FILE_DIRECTORY_FILE, 0),
        Request::Directory => (FILE_OPEN, FILE_OPEN_REPARSE_POINT, 0),
        Request::Lock => (
            FILE_OPEN_IF,
            FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
            GENERIC_READ | GENERIC_WRITE,
        ),
        Request::Remove => (
            FILE_OPEN,
            FILE_OPEN_REPARSE_POINT | FILE_NON_DIRECTORY_FILE,
            DELETE,
        ),
        Request::Temp => (
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE,
            GENERIC_READ | GENERIC_WRITE | WRITE_DAC | WRITE_OWNER | DELETE,
        ),
    };
    let mut handle = null_mut();
    let mut status = IO_STATUS_BLOCK::default();
    let _pins = before_call()?;
    // SAFETY: all buffers, the descriptor and parent handle live through
    // this synchronous request. Only success transfers an owned handle.
    unsafe {
        let result = NtCreateFile(
            &mut handle,
            FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE | access,
            &attrs,
            &mut status,
            null(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            how,
            options | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        );
        if result != 0 {
            return Err(io::Error::from_raw_os_error(RtlNtStatusToDosError(result) as i32).into());
        }
        let file = File::from_raw_handle(handle);
        if matches!(request, Request::Directory) {
            identity(&file)?;
        } else {
            info(&file)?;
        }
        Ok(file)
    }
}

pub(super) fn child(
    parent: &File,
    name: &OsStr,
    before_create: impl FnOnce() -> Result<Vec<File>, Error>,
) -> Result<File, Error> {
    match relative(parent, name, Request::Directory, None, || Ok(Vec::new())) {
        Ok(file) => return Ok(file),
        Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    with_descriptor(Kind::Directory.flags(), |sd, _| {
        match relative(parent, name, Request::Directory, Some(sd), before_create) {
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::AlreadyExists => {
                relative(parent, name, Request::Directory, None, || Ok(Vec::new()))
            }
            result => result,
        }
    })
}

fn succeeded(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

// Keep TOKEN_USER and the variable-length SID in the same aligned allocation.
fn current_user() -> io::Result<Box<[usize]>> {
    let bytes = size_of::<TOKEN_USER>() + SECURITY_MAX_SID_SIZE as usize;
    let mut buffer = vec![0usize; bytes.div_ceil(size_of::<usize>())].into_boxed_slice();
    let mut token = null_mut();
    // SAFETY: query the process token into a pointer-aligned buffer and close
    // the handle on either outcome. The returned SID points into the buffer.
    unsafe {
        succeeded(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY,
            &mut token,
        ))?;
        let mut written = 0;
        let result = succeeded(GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            bytes as u32,
            &mut written,
        ));
        CloseHandle(token);
        result?;
    }
    Ok(buffer)
}

fn with_descriptor<T>(
    flags: u32,
    action: impl FnOnce(&mut SECURITY_DESCRIPTOR, PSID) -> Result<T, Error>,
) -> Result<T, Error> {
    let user = current_user()?;
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let mut storage = [0u32;
        (size_of::<ACL>() + size_of::<ACCESS_ALLOWED_ACE>() + SECURITY_MAX_SID_SIZE as usize)
            .div_ceil(4)];
    let acl = storage.as_mut_ptr().cast();
    let sd = addr_of_mut!(descriptor).cast();
    // SAFETY: the SID, DWORD-aligned ACL and descriptor all outlive the
    // synchronous descriptor callback. Never create with an inherited ACL.
    unsafe {
        let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        succeeded(InitializeAcl(
            acl,
            size_of_val(&storage) as u32,
            ACL_REVISION,
        ))?;
        succeeded(AddAccessAllowedAceEx(
            acl,
            ACL_REVISION,
            flags,
            FILE_ALL_ACCESS,
            sid,
        ))?;
        succeeded(InitializeSecurityDescriptor(
            sd,
            SECURITY_DESCRIPTOR_REVISION,
        ))?;
        succeeded(SetSecurityDescriptorDacl(sd, 1, acl, 0))?;
        succeeded(SetSecurityDescriptorControl(
            sd,
            SE_DACL_PROTECTED,
            SE_DACL_PROTECTED,
        ))?;
        succeeded(SetSecurityDescriptorOwner(sd, sid, 0))?;
        action(&mut descriptor, sid)
    }
}

pub(super) fn verify_directory(dir: &File) -> Result<(), Error> {
    verify(dir, Kind::Directory)
}

pub(super) fn verify_file(path: &Path) -> Result<(), Error> {
    let file = open(path)?;
    if info(&file)?.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        return Err(Error::InsecurePermissions);
    }
    verify(&file, Kind::File)
}

pub(crate) fn security_descriptor(file: &File) -> Result<Vec<usize>, Error> {
    const REQUEST: u32 = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let mut needed = 0;
    // SAFETY: request the size first, then read into an aligned buffer
    // that stays live for the owner and ACL comparisons.
    unsafe {
        GetKernelObjectSecurity(file.as_raw_handle(), REQUEST, null_mut(), 0, &mut needed);
        if needed == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let mut storage = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
        let sd = storage.as_mut_ptr().cast();
        succeeded(GetKernelObjectSecurity(
            file.as_raw_handle(),
            REQUEST,
            sd,
            needed,
            &mut needed,
        ))?;
        Ok(storage)
    }
}

fn verify(file: &File, kind: Kind) -> Result<(), Error> {
    let user = current_user()?;
    let mut storage = security_descriptor(file)?;
    // SAFETY: both aligned buffers stay live through the comparison.
    unsafe {
        verify_descriptor(
            storage.as_mut_ptr().cast(),
            (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid,
            kind,
        )
    }
}

// Reject parents where an unrelated principal can replace a config entry
// or claim a missing name. This permits ordinary inherited read access.
fn check_parent(parent: &File) -> Result<(), Error> {
    let user = current_user()?;
    let mut storage = security_descriptor(parent)?;
    let sd = storage.as_mut_ptr().cast();
    const MUTATE: u32 = GENERIC_WRITE
        | GENERIC_ALL
        | WRITE_DAC
        | WRITE_OWNER
        | DELETE
        | FILE_ADD_FILE
        | FILE_ADD_SUBDIRECTORY
        | FILE_DELETE_CHILD;
    // SAFETY: the owner, DACL and ACEs borrow the OS descriptor buffer.
    // Only standard allow ACEs are cast to ACCESS_ALLOWED_ACE.
    unsafe {
        let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let trusted = |who: PSID| {
            !who.is_null()
                && (EqualSid(who, sid) != 0
                    || IsWellKnownSid(who, WinLocalSystemSid) != 0
                    || IsWellKnownSid(who, WinBuiltinAdministratorsSid) != 0)
        };
        let (mut owner, mut defaulted) = (null_mut(), 0);
        succeeded(GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted))?;
        let (mut present, mut acl) = (0, null_mut());
        succeeded(GetSecurityDescriptorDacl(
            sd,
            &mut present,
            &mut acl,
            &mut defaulted,
        ))?;
        if !trusted(owner) || present == 0 || acl.is_null() {
            return Err(Error::InsecurePermissions);
        }
        for index in 0..(*acl).AceCount {
            let mut raw = null_mut();
            succeeded(GetAce(acl, index.into(), &mut raw))?;
            let header = &*raw.cast::<ACE_HEADER>();
            if header.AceFlags as u32 & INHERIT_ONLY_ACE != 0
                || header.AceType as u32 == ACCESS_DENIED_ACE_TYPE
            {
                continue;
            }
            if header.AceType as u32 != ACCESS_ALLOWED_ACE_TYPE {
                return Err(Error::InsecurePermissions);
            }
            let ace = raw.cast::<ACCESS_ALLOWED_ACE>();
            if (*ace).Mask & MUTATE != 0 && !trusted(addr_of_mut!((*ace).SidStart).cast()) {
                return Err(Error::InsecurePermissions);
            }
        }
    }
    Ok(())
}

// Pin every existing component against rename and reparse updates until
// NtCreateFile completes, including the link itself, not just its target.
pub(super) fn guard_config(source: &Path, resolved: &Path) -> Result<Vec<File>, Error> {
    let mut pins = Vec::new();
    for path in [source, resolved] {
        let mut need_parent = true;
        for entry in path.ancestors() {
            let file = match OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(entry)
            {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            if need_parent && entry != path {
                let parent = open(&std::fs::canonicalize(entry)?)?;
                check_parent(&parent)?;
                pins.push(parent);
                need_parent = false;
            }
            pins.push(file);
        }
        if source == resolved {
            break;
        }
    }
    Ok(pins)
}

// SAFETY: caller keeps the descriptor and token SID valid.
unsafe fn require_owner(sd: PSECURITY_DESCRIPTOR, sid: PSID) -> Result<(), Error> {
    let mut owner = null_mut();
    let mut owner_defaulted = 0;
    succeeded(GetSecurityDescriptorOwner(
        sd,
        &mut owner,
        &mut owner_defaulted,
    ))?;
    if owner.is_null() || EqualSid(owner, sid) == 0 {
        return Err(Error::InsecurePermissions);
    }
    Ok(())
}

// SAFETY: caller keeps the descriptor, its ACL and both SIDs valid.
unsafe fn verify_descriptor(sd: PSECURITY_DESCRIPTOR, sid: PSID, kind: Kind) -> Result<(), Error> {
    require_owner(sd, sid)?;
    let (mut control, mut revision) = (0, 0);
    succeeded(GetSecurityDescriptorControl(
        sd,
        &mut control,
        &mut revision,
    ))?;
    let (mut present, mut acl, mut defaulted) = (0, null_mut(), 0);
    succeeded(GetSecurityDescriptorDacl(
        sd,
        &mut present,
        &mut acl,
        &mut defaulted,
    ))?;
    if control & SE_DACL_PROTECTED == 0 || present == 0 || acl.is_null() || (*acl).AceCount != 1 {
        return Err(Error::InsecurePermissions);
    }
    let mut raw = null_mut();
    succeeded(GetAce(acl, 0, &mut raw))?;
    let header = &*raw.cast::<ACE_HEADER>();
    if header.AceType as u32 != ACCESS_ALLOWED_ACE_TYPE || header.AceFlags as u32 != kind.flags() {
        return Err(Error::InsecurePermissions);
    }
    let ace = raw.cast::<ACCESS_ALLOWED_ACE>();

    if (*ace).Mask != FILE_ALL_ACCESS || EqualSid(addr_of_mut!((*ace).SidStart).cast(), sid) == 0 {
        return Err(Error::InsecurePermissions);
    }
    Ok(())
}

pub(crate) fn require_single_link(file: &File) -> Result<(), Error> {
    if info(file)?.nNumberOfLinks != 1 {
        return Err(Error::InvalidDestination);
    }
    Ok(())
}

pub(crate) fn verify_private(file: &File) -> Result<(), Error> {
    let data = info(file)?;
    if data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 || data.nNumberOfLinks != 1 {
        return Err(Error::InsecurePermissions);
    }
    verify(file, Kind::File)
}

pub(crate) fn lock_file(parent: &File) -> Result<File, Error> {
    let file = with_descriptor(0, |sd, _| {
        relative(
            parent,
            OsStr::new("process.lock"),
            Request::Lock,
            Some(sd),
            || Ok(Vec::new()),
        )
    })?;
    verify_private(&file)?;
    Ok(file)
}

mod access;
pub(crate) use access::{check_single_stream, Access};
mod parent;
pub(crate) use parent::{delete_handle, FileId, Parent};

pub(crate) fn open_target(path: &Path, restricted: bool) -> Result<File, Error> {
    let file = OpenOptions::new()
        .access_mode(GENERIC_READ | if restricted { WRITE_DAC } else { 0 })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if info(&file)?.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        return Err(Error::InvalidDestination);
    }
    Ok(file)
}

pub(crate) fn restrict(file: &File) -> Result<(), Error> {
    use windows_sys::Win32::Security::Authorization::{SetSecurityInfo, SE_FILE_OBJECT};
    if info(file)?.nNumberOfLinks != 1 {
        return Err(Error::InsecurePermissions);
    }
    let mut current = security_descriptor(file)?;
    with_descriptor(0, |sd, sid| {
        // Accept loose or inherited grants only on a current-user-owned file.
        // SAFETY: both descriptors and the handle stay live through the call.
        unsafe {
            require_owner(current.as_mut_ptr().cast(), sid)?;
            let code = SetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                sd.Dacl,
                null(),
            );
            if code != 0 {
                return Err(io::Error::from_raw_os_error(code as i32).into());
            }
        }
        verify_private(file)
    })
}

// Elevated tokens may default to a group owner. Exercise the inherited-DACL
// case on a genuinely user-owned file without relaxing restrict's SID check.
#[cfg(any(test, feature = "cas-test-hooks"))]
pub(crate) fn create_inherited_fixture(path: &Path) -> Result<(), Error> {
    use std::io::Write;
    use windows_sys::Win32::Security::Authorization::{SetSecurityInfo, SE_FILE_OBJECT};
    let dir = Parent::pin(path.parent().unwrap())?;
    let mut file = dir.new_temp(path.file_name().unwrap())?;
    verify_private(&file)?;
    file.write_all(b"example")?;
    with_descriptor(0, |sd, _| {
        // SAFETY: the handle and explicit user ACE stay live through this call.
        let code = unsafe {
            SetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | UNPROTECTED_DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                sd.Dacl,
                null(),
            )
        };
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code as i32).into());
        }
        Ok(())
    })
}

// Change the sole user ACE on an isolated private directory or file. Use
// a protected legacy DACL so this fixture exercises direct replacement.
#[cfg(test)]
pub(crate) fn set_fixture_access(path: &Path, mask: u32) -> Result<(), Error> {
    let file = OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut data = security_descriptor(&file)?;
    let sd = data.as_mut_ptr().cast();
    let (mut present, mut defaulted, mut acl) = (0, 0, null_mut());
    // SAFETY: the validated single allow ACE resides in the mutable OS
    // descriptor, which stays live until the synchronous write completes.
    unsafe {
        succeeded(GetSecurityDescriptorDacl(
            sd,
            &mut present,
            &mut acl,
            &mut defaulted,
        ))?;
        assert!(present != 0 && !acl.is_null() && (*acl).AceCount == 1);
        let mut ace = null_mut();
        succeeded(GetAce(acl, 0, &mut ace))?;
        assert_eq!(
            (*ace.cast::<ACE_HEADER>()).AceType as u32,
            ACCESS_ALLOWED_ACE_TYPE
        );
        (*ace.cast::<ACCESS_ALLOWED_ACE>()).Mask = mask;
        succeeded(SetSecurityDescriptorControl(
            sd,
            SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ,
            0,
        ))?;
        let status = NtSetSecurityObject(file.as_raw_handle(), DACL_SECURITY_INFORMATION, sd);
        if status != 0 {
            return Err(io::Error::from_raw_os_error(RtlNtStatusToDosError(status) as i32).into());
        }
    }
    Ok(())
}

pub(crate) fn replace_existing(path: &Path, temp: &Path) -> io::Result<()> {
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let (target, source) = (wide(path), wide(temp));
    // SAFETY: canonical NUL-terminated paths, no backup or reserved arguments.
    unsafe {
        succeeded(ReplaceFileW(
            target.as_ptr(),
            source.as_ptr(),
            null(),
            REPLACEFILE_IGNORE_MERGE_ERRORS,
            null(),
            null(),
        ))
    }
}

pub(crate) fn dead(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{ERROR_INVALID_PARAMETER, WAIT_OBJECT_0},
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };
    // SAFETY: only query a process handle and close it on success.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if process.is_null() {
            return io::Error::last_os_error().raw_os_error()
                == Some(ERROR_INVALID_PARAMETER as i32);
        }
        let exited = WaitForSingleObject(process, 0) == WAIT_OBJECT_0;
        CloseHandle(process);
        exited
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_must_match_even_with_private_dacl() {
        with_descriptor(Kind::Directory.flags(), |descriptor, sid| {
            let mut world = [0u32; (SECURITY_MAX_SID_SIZE as usize).div_ceil(4)];
            let mut len = size_of_val(&world) as u32;
            let foreign = world.as_mut_ptr().cast();
            let sd = std::ptr::from_mut(descriptor).cast();
            // SAFETY: descriptor and world SID storage outlive both checks.
            unsafe {
                verify_descriptor(sd, sid, Kind::Directory)?;
                succeeded(CreateWellKnownSid(
                    WinWorldSid,
                    null_mut(),
                    foreign,
                    &mut len,
                ))?;
                succeeded(SetSecurityDescriptorOwner(sd, foreign, 0))?;
                assert!(matches!(
                    require_owner(sd, sid),
                    Err(Error::InsecurePermissions)
                ));
                assert!(matches!(
                    verify_descriptor(sd, sid, Kind::Directory),
                    Err(Error::InsecurePermissions)
                ));
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn require_exact_propagation_for_each_object_kind() {
        let both = OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE;
        for flags in [
            0,
            OBJECT_INHERIT_ACE,
            CONTAINER_INHERIT_ACE,
            both,
            both | NO_PROPAGATE_INHERIT_ACE,
        ] {
            with_descriptor(flags, |descriptor, sid| {
                let sd = std::ptr::from_mut(descriptor).cast();
                // SAFETY: all referenced storage is live during this callback.
                unsafe {
                    assert_eq!(
                        verify_descriptor(sd, sid, Kind::Directory).is_ok(),
                        flags == both
                    );
                    assert_eq!(verify_descriptor(sd, sid, Kind::File).is_ok(), flags == 0);
                }
                Ok(())
            })
            .unwrap();
        }
    }
}
