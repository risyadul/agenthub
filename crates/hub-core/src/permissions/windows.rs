use crate::Error;
use std::{
    fs, io,
    mem::size_of,
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr::{addr_of_mut, null_mut},
};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    Security::*,
    Storage::FileSystem::{CreateDirectoryW, FILE_ALL_ACCESS},
    System::{
        SystemServices::{ACCESS_ALLOWED_ACE_TYPE, SECURITY_DESCRIPTOR_REVISION},
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
    if name.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    name.push(0);
    Ok(name)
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

pub(super) fn create(path: &Path) -> Result<(), Error> {
    let name = wide(path)?;
    fs::create_dir_all(path.parent().ok_or(Error::InvalidDataDir)?)?;
    let user = current_user()?;
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let mut storage = [0u32;
        (size_of::<ACL>() + size_of::<ACCESS_ALLOWED_ACE>() + SECURITY_MAX_SID_SIZE as usize)
            .div_ceil(4)];
    let acl = storage.as_mut_ptr().cast();
    let sd = addr_of_mut!(descriptor).cast();
    // SAFETY: the SID, DWORD-aligned ACL and descriptor all outlive the
    // synchronous CreateDirectoryW call. Never create with an inherited ACL.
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
            OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE,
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
        let attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        if let Err(e) = succeeded(CreateDirectoryW(name.as_ptr(), &attrs)) {
            if e.kind() != io::ErrorKind::AlreadyExists {
                return Err(e.into());
            }
        }
    }
    Ok(())
}

pub(super) fn verify(path: &Path) -> Result<(), Error> {
    let name = wide(path)?;
    let user = current_user()?;
    let mut needed = 0;
    // SAFETY: read the self-relative descriptor into aligned storage sized by
    // Windows. The DACL and its sole ACE borrow that buffer until comparison.
    unsafe {
        GetFileSecurityW(
            name.as_ptr(),
            DACL_SECURITY_INFORMATION,
            null_mut(),
            0,
            &mut needed,
        );
        if needed == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let mut storage = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
        let sd = storage.as_mut_ptr().cast();
        succeeded(GetFileSecurityW(
            name.as_ptr(),
            DACL_SECURITY_INFORMATION,
            sd,
            needed,
            &mut needed,
        ))?;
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
        if control & SE_DACL_PROTECTED == 0 || present == 0 || acl.is_null() || (*acl).AceCount != 1
        {
            return Err(Error::InsecurePermissions);
        }
        let mut raw = null_mut();
        succeeded(GetAce(acl, 0, &mut raw))?;
        let header = &*raw.cast::<ACE_HEADER>();
        if header.AceType as u32 != ACCESS_ALLOWED_ACE_TYPE
            || header.AceFlags as u32 & (INHERITED_ACE | INHERIT_ONLY_ACE) != 0
        {
            return Err(Error::InsecurePermissions);
        }
        let ace = raw.cast::<ACCESS_ALLOWED_ACE>();
        let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        if (*ace).Mask != FILE_ALL_ACCESS
            || EqualSid(addr_of_mut!((*ace).SidStart).cast(), sid) == 0
        {
            return Err(Error::InsecurePermissions);
        }
    }
    Ok(())
}
