//! Capture the security policy, independently of descriptor offsets and ACL
//! allocation padding. Each ACE includes its type, flags, mask and SID data.
use super::*;

pub(crate) struct Access {
    descriptor: Vec<usize>,
    owner: Vec<u8>,
    control: u16,
    revision: u8,
    attributes: u32,
    aces: Vec<Vec<u8>>,
}

impl PartialEq for Access {
    fn eq(&self, other: &Self) -> bool {
        self.owner == other.owner
            && self.control == other.control
            && self.attributes == other.attributes
            && self.revision == other.revision
            && self.aces == other.aces
    }
}

impl Access {
    pub(crate) fn snapshot(file: &File) -> Result<Self, Error> {
        let mut descriptor = security_descriptor(file)?;
        let sd = descriptor.as_mut_ptr().cast();
        let (mut owner, mut defaulted) = (null_mut(), 0);
        let (mut present, mut acl) = (0, null_mut());
        let (mut control, mut revision) = (0, 0);
        // SAFETY: all pointers below borrow the kernel-returned, aligned
        // descriptor until its SID and ordered ACEs have been copied.
        unsafe {
            succeeded(GetSecurityDescriptorControl(
                sd,
                &mut control,
                &mut revision,
            ))?;
            succeeded(GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted))?;
            succeeded(GetSecurityDescriptorDacl(
                sd,
                &mut present,
                &mut acl,
                &mut defaulted,
            ))?;
            if owner.is_null()
                || IsValidSid(owner) == 0
                || present == 0
                || acl.is_null()
                || IsValidAcl(acl) == 0
            {
                return Err(Error::InsecurePermissions);
            }
            let owner =
                std::slice::from_raw_parts(owner.cast::<u8>(), GetLengthSid(owner) as usize)
                    .to_vec();
            let mut aces = Vec::with_capacity((*acl).AceCount.into());
            for i in 0..(*acl).AceCount {
                let mut ace = null_mut();
                succeeded(GetAce(acl, i.into(), &mut ace))?;
                let size = (*ace.cast::<ACE_HEADER>()).AceSize;
                aces.push(std::slice::from_raw_parts(ace.cast::<u8>(), size.into()).to_vec());
            }
            let snapshot = Self {
                owner,
                control: control & (SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED | SE_DACL_DEFAULTED),
                revision: (*acl).AclRevision,
                attributes: info(file)?.dwFileAttributes
                    & !(FILE_ATTRIBUTE_NORMAL | FILE_ATTRIBUTE_ARCHIVE),
                aces,
                descriptor,
            };
            if snapshot.direct_rename() {
                check_single_stream(file)?;
            }
            Ok(snapshot)
        }
    }

    pub(crate) fn protected(&self) -> bool {
        self.control & SE_DACL_PROTECTED != 0
    }

    // ReplaceFileW converts legacy ACLs to auto-inheritance, and can
    // append parent grants to unprotected ACLs during that conversion.
    pub(crate) fn direct_rename(&self) -> bool {
        !self.protected() || self.control & SE_DACL_AUTO_INHERITED == 0
    }

    #[cfg(test)]
    pub(crate) fn has_inherited_ace(&self) -> bool {
        self.aces
            .iter()
            .any(|ace| u32::from(ace[1]) & INHERITED_ACE != 0)
    }

    pub(crate) fn still_matches(&self, file: &File) -> Result<bool, Error> {
        Ok(Self::snapshot(file)? == *self)
    }

    pub(crate) fn apply(&self, temp: &File) -> Result<(), Error> {
        let current = Self::snapshot(temp)?;
        if *self == current {
            return Ok(());
        }
        if self.attributes != current.attributes {
            return Err(Error::InsecurePermissions);
        }
        let mut request = DACL_SECURITY_INFORMATION;
        if self.owner != current.owner {
            request |= OWNER_SECURITY_INFORMATION;
        }
        // Restore the captured descriptor directly on the pinned sibling.
        // SetSecurityInfo with UNPROTECTED_DACL_SECURITY_INFORMATION would
        // recompute inheritance, duplicating grants on legacy ACLs.
        let mut storage = self.descriptor.clone();
        let sd = storage.as_mut_ptr().cast();
        // SAFETY: sd is a live self-relative descriptor, including the owner
        // and ACL. The handle was created with WRITE_DAC and WRITE_OWNER.
        unsafe {
            if self.control & SE_DACL_AUTO_INHERITED != 0 {
                succeeded(SetSecurityDescriptorControl(
                    sd,
                    SE_DACL_AUTO_INHERIT_REQ,
                    SE_DACL_AUTO_INHERIT_REQ,
                ))?;
            }
            let status = NtSetSecurityObject(temp.as_raw_handle(), request, sd);
            if status != 0 {
                return Err(
                    io::Error::from_raw_os_error(RtlNtStatusToDosError(status) as i32).into(),
                );
            }
        }
        if !self.still_matches(temp)? {
            return Err(Error::InsecurePermissions);
        }
        Ok(())
    }
}

// A direct rename does not merge alternate data streams. Never silently
// discard one (for example Zone.Identifier).
pub(crate) fn check_single_stream(file: &File) -> Result<(), Error> {
    let mut buffer = [0u64; 128];
    // SAFETY: FILE_STREAM_INFO requires 8-byte alignment. The first DWORD
    // is NextEntryOffset. Additional streams or a short buffer fail closed.
    unsafe {
        succeeded(GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStreamInfo,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
        ))?;
        if (*buffer.as_ptr().cast::<FILE_STREAM_INFO>()).NextEntryOffset != 0 {
            return Err(Error::InsecurePermissions);
        }
    }
    Ok(())
}
