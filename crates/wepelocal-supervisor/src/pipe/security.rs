use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES,
    TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, READ_CONTROL,
    SYNCHRONIZE,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::{Error, last_error, win32_code};

// Do not request GENERIC_WRITE: it includes FILE_CREATE_PIPE_INSTANCE for pipes.
pub(super) const CLIENT_ACCESS: u32 = FILE_READ_DATA
    | FILE_WRITE_DATA
    | FILE_READ_ATTRIBUTES
    | FILE_WRITE_ATTRIBUTES
    | READ_CONTROL
    | SYNCHRONIZE;

pub(super) struct CurrentUser(Vec<usize>);

impl CurrentUser {
    pub(super) fn query() -> Result<Self, Error> {
        let mut raw = null_mut();
        // SAFETY: The process pseudo-handle is valid and `raw` is writable.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0 {
            return Err(last_error("OpenProcessToken"));
        }
        // SAFETY: OpenProcessToken returned a new owned handle.
        let token = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut size = 0;
        // SAFETY: The null, zero-length buffer queries the required size into `size`.
        let probe = unsafe {
            GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size)
        };
        if probe != 0
            || win32_code() != ERROR_INSUFFICIENT_BUFFER
            || (size as usize) < size_of::<TOKEN_USER>()
        {
            return Err(last_error("GetTokenInformation(size)"));
        }
        let mut buffer = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        // SAFETY: `buffer` is pointer-aligned and has space for `size` bytes.
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                buffer.as_mut_ptr().cast(),
                size,
                &mut size,
            )
        } == 0
        {
            return Err(last_error("GetTokenInformation(TokenUser)"));
        }
        Ok(Self(buffer))
    }

    fn sid(&self) -> PSID {
        // SAFETY: GetTokenInformation initialized the aligned TOKEN_USER at the start of
        // the buffer; its SID points into the same live allocation.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    pub(super) fn verify_owner(&self, handle: &OwnedHandle) -> Result<(), Error> {
        let mut owner = null_mut();
        let mut descriptor = null_mut();
        // SAFETY: `handle` has READ_CONTROL and both output slots are writable.
        let code = unsafe {
            GetSecurityInfo(
                handle.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut descriptor,
            )
        };
        if code != 0 {
            return Err(Error::Windows {
                operation: "GetSecurityInfo",
                code,
            });
        }
        let _descriptor = LocalAllocation(descriptor);
        // SAFETY: The non-null owner SID points into the live returned descriptor.
        if owner.is_null() || unsafe { EqualSid(owner, self.sid()) } == 0 {
            return Err(Error::UnexpectedOwner);
        }
        Ok(())
    }
}

pub(super) fn current_user_descriptor() -> Result<Descriptor, Error> {
    descriptor_for_current_user(&format!("(A;;0x{CLIENT_ACCESS:x};;;{{sid}})"))
}

pub(crate) fn verify_private_directory(path: &std::path::Path) -> Result<(), Error> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::Authorization::GetNamedSecurityInfoW;
    use windows_sys::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACL, CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, GetAce,
        GetSecurityDescriptorControl, OBJECT_INHERIT_ACE, SE_DACL_PROTECTED,
    };
    use windows_sys::Win32::Storage::FileSystem::FILE_ALL_ACCESS;
    let user = CurrentUser::query()?;
    let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
    if name.contains(&0) {
        return Err(Error::UnexpectedOwner);
    }
    name.push(0);
    let mut owner = null_mut();
    let mut acl: *mut ACL = null_mut();
    let mut sd = null_mut();
    // SAFETY: Path is terminated and all requested outputs are writable.
    let code = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut sd,
        )
    };
    if code != 0 {
        return Err(Error::Windows {
            operation: "GetNamedSecurityInfoW",
            code,
        });
    }
    let _allocation = LocalAllocation(sd);
    let mut control = 0;
    let mut revision = 0;
    // SAFETY: Owner, descriptor and ACL point into the live returned allocation.
    if owner.is_null()
        || acl.is_null()
        || unsafe {
            EqualSid(owner, user.sid()) == 0
                || GetSecurityDescriptorControl(sd, &mut control, &mut revision) == 0
        }
    {
        return Err(Error::UnexpectedOwner);
    }
    if control & SE_DACL_PROTECTED == 0 {
        return Err(Error::UnexpectedOwner);
    }
    // MariaDB's installer can append a second allow entry for the same account.
    let mut inheritable_access = 0;
    // SAFETY: The ACL is live and was supplied by Windows.
    for index in 0..u32::from(unsafe { (*acl).AceCount }) {
        let mut ace = null_mut();
        if unsafe { GetAce(acl, index, &mut ace) } == 0 {
            return Err(last_error("GetAce"));
        }
        let header = unsafe { &*ace.cast::<windows_sys::Win32::Security::ACE_HEADER>() };
        if header.AceType != 0 || usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>() {
            return Err(Error::UnexpectedOwner);
        }
        // SAFETY: Checked the record type and minimum size before reading its SID.
        let ace = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
        if unsafe { EqualSid((&raw const ace.SidStart).cast_mut().cast(), user.sid()) } == 0 {
            return Err(Error::UnexpectedOwner);
        }
        if u32::from(header.AceFlags) == (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE) {
            inheritable_access |= ace.Mask;
        }
    }
    if inheritable_access & FILE_ALL_ACCESS != FILE_ALL_ACCESS {
        return Err(Error::UnexpectedOwner);
    }
    Ok(())
}

pub(crate) fn reset_new_database_directory_acl(path: &std::path::Path) -> Result<(), Error> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::Authorization::SetNamedSecurityInfoW;
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, PROTECTED_DACL_SECURITY_INFORMATION,
    };
    let descriptor = private_directory_descriptor()?;
    let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
    if name.contains(&0) {
        return Err(Error::UnexpectedOwner);
    }
    name.push(0);
    let mut present = 0;
    let mut defaulted = 0;
    let mut dacl = null_mut();
    // SAFETY: The descriptor and writable result slots are valid; it owns the returned ACL.
    if unsafe { GetSecurityDescriptorDacl(descriptor.0.0, &mut present, &mut dacl, &mut defaulted) }
        == 0
        || present == 0
        || dacl.is_null()
    {
        return Err(last_error("GetSecurityDescriptorDacl"));
    }
    // SAFETY: The path is NUL terminated and the ACL allocation remains live.
    let code = unsafe {
        SetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            dacl,
            null_mut(),
        )
    };
    if code != 0 {
        return Err(Error::Windows {
            operation: "SetNamedSecurityInfoW",
            code,
        });
    }
    verify_private_directory(path)
}

pub(crate) fn private_directory_descriptor() -> Result<Descriptor, Error> {
    descriptor_for_current_user("(A;OICI;FA;;;{sid})")
}

fn descriptor_for_current_user(ace: &str) -> Result<Descriptor, Error> {
    let user = CurrentUser::query()?;
    let mut sid_text = null_mut();
    // SAFETY: The SID is valid for the lifetime of `user` and the output slot is writable.
    if unsafe { ConvertSidToStringSidW(user.sid(), &mut sid_text) } == 0 {
        return Err(last_error("ConvertSidToStringSidW"));
    }
    let _sid_text = LocalAllocation(sid_text.cast());
    // SAFETY: ConvertSidToStringSidW returned a NUL-terminated string of ASCII SID characters.
    let sid = unsafe {
        (0..)
            .map(|i| *sid_text.add(i))
            .take_while(|&ch| ch != 0)
            .map(|ch| char::from(ch as u8))
            .collect::<String>()
    };
    // Protected, non-null DACL with one allow ACE; set the owner explicitly because
    // an elevated token can otherwise default to the Administrators group.
    let sddl: Vec<u16> = format!("O:{sid}D:P{}", ace.replace("{sid}", &sid))
        .encode_utf16()
        .chain([0])
        .collect();
    let mut descriptor = null_mut();
    // SAFETY: `sddl` is NUL-terminated and `descriptor` is a writable output slot.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        return Err(last_error(
            "ConvertStringSecurityDescriptorToSecurityDescriptorW",
        ));
    }
    Ok(Descriptor(LocalAllocation(descriptor)))
}

pub(crate) struct Descriptor(LocalAllocation);

impl Descriptor {
    // Keep this descriptor alive until the CreateNamedPipeW call returns.
    pub(crate) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: 0,
        }
    }
}

struct LocalAllocation(*mut c_void);

#[cfg(test)]
#[test]
fn live_pipe_dacl_grants_only_current_account() {
    use super::{Listener, tests::test_name};
    use windows_sys::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, DACL_SECURITY_INFORMATION, GetAce,
        GetSecurityDescriptorControl, SE_DACL_PROTECTED,
    };

    let listener = Listener::bind(&test_name()).unwrap();
    let user = CurrentUser::query().unwrap();
    let mut descriptor = null_mut();
    let mut owner = null_mut();
    let mut dacl = null_mut();
    let mut control = 0;
    let mut revision = 0;
    let mut ace = null_mut();
    // SAFETY: The listener is live, output slots are writable, and the ACL,
    // ACE and SIDs are used only while their enclosing descriptor is live.
    unsafe {
        assert_eq!(
            GetSecurityInfo(
                listener.raw().unwrap(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                &mut dacl,
                null_mut(),
                &mut descriptor
            ),
            0
        );
        let descriptor = LocalAllocation(descriptor);
        assert_ne!(
            GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision),
            0
        );
        assert_ne!(control & SE_DACL_PROTECTED, 0);
        assert!(!owner.is_null());
        assert_ne!(EqualSid(owner, user.sid()), 0);
        assert!(!dacl.is_null());
        assert_eq!((*dacl).AceCount, 1);
        assert_ne!(GetAce(dacl, 0, &mut ace), 0);
        assert_eq!((*ace.cast::<ACE_HEADER>()).AceType, 0); // ACCESS_ALLOWED_ACE_TYPE
        let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
        assert_eq!((*ace).Mask, CLIENT_ACCESS);
        assert_ne!(EqualSid((&raw mut (*ace).SidStart).cast(), user.sid()), 0);
    }
}

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        // SAFETY: The allocation was returned by an API that requires LocalFree.
        unsafe { LocalFree(self.0) };
    }
}
