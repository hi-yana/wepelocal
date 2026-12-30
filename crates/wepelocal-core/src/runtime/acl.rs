use crate::errors::{Error, Result};
use std::{
    ffi::{OsString, c_void},
    fs,
    mem::size_of,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, Prefix},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, GENERIC_ALL, GENERIC_WRITE, LocalFree},
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
        Authorization::{ConvertStringSidToSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT},
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetTokenInformation, INHERIT_ONLY_ACE,
        IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser,
        WinBuiltinAdministratorsSid, WinLocalSystemSid,
    },
    Storage::FileSystem::{
        DELETE, FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_DELETE_CHILD, FILE_WRITE_ATTRIBUTES, FILE_WRITE_EA, GetDriveTypeW, QueryDosDeviceW,
        WRITE_DAC, WRITE_OWNER,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

const ANCESTOR: u32 = DELETE
    | FILE_DELETE_CHILD
    | WRITE_DAC
    | WRITE_OWNER
    | GENERIC_ALL
    | GENERIC_WRITE
    | FILE_WRITE_ATTRIBUTES
    | FILE_WRITE_EA
    | FILE_ADD_FILE;
const MODIFY: u32 = ANCESTOR | FILE_ADD_SUBDIRECTORY;

struct Local(*mut c_void);
impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: The security APIs allocate these results with LocalAlloc.
        unsafe { LocalFree(self.0) };
    }
}

pub(super) struct RuntimeAcl {
    user: Vec<usize>,
    installer: Local,
}

impl RuntimeAcl {
    pub(super) fn new() -> Result<Self> {
        let mut token = null_mut();
        // SAFETY: Process pseudo-handle and writable output slot.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(Error::UnsafeRuntimeLocation);
        }
        // SAFETY: The call transferred a new token handle.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut size = 0;
        // SAFETY: Null buffer requests the required size.
        unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size) };
        if std::io::Error::last_os_error().raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32)
            || (size as usize) < size_of::<TOKEN_USER>()
        {
            return Err(Error::UnsafeRuntimeLocation);
        }
        let mut user = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        // SAFETY: The aligned buffer has the requested capacity and remains live.
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                user.as_mut_ptr().cast(),
                size,
                &mut size,
            )
        } == 0
        {
            return Err(Error::UnsafeRuntimeLocation);
        }
        let sid: Vec<u16> = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"
            .encode_utf16()
            .chain([0])
            .collect();
        let mut installer = null_mut();
        // SAFETY: TrustedInstaller SID is NUL-terminated and output is writable.
        if unsafe { ConvertStringSidToSidW(sid.as_ptr(), &mut installer) } == 0 {
            return Err(Error::UnsafeRuntimeLocation);
        }
        Ok(Self {
            user,
            installer: Local(installer),
        })
    }

    pub(super) fn location(&self, path: &Path) -> Result<()> {
        crate::storage::safely_located(path)?;
        let canonical = fs::canonicalize(path)?;
        if !matches!(canonical.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::VerbatimDisk(_)))
        {
            return Err(Error::UnsafeRuntimeLocation);
        }
        let normalized: std::path::PathBuf = path.components().collect();
        let path = normalized.as_path();
        let dos = OsString::from_wide(
            &canonical
                .as_os_str()
                .encode_wide()
                .skip(4)
                .collect::<Vec<_>>(),
        );
        // Only accept ordinary drive paths: aliases could hide writable ancestors.
        if dos != path.as_os_str()
            && !Path::new(&dos)
                .to_str()
                .zip(path.to_str())
                .is_some_and(|(a, b)| a.eq_ignore_ascii_case(&b.replace('/', "\\")))
        {
            return Err(Error::UnsafeRuntimeLocation);
        }
        let prefix = match path.components().next() {
            Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)) => prefix,
            _ => return Err(Error::UnsafeRuntimeLocation),
        };
        let drive: Vec<_> = prefix
            .as_os_str()
            .encode_wide()
            .chain([u16::from(b'\\'), 0])
            .collect();
        // SAFETY: Drive root is terminated. Only local removable and fixed volumes are allowed.
        if !matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3) {
            return Err(Error::UnsafeRuntimeLocation);
        }
        let mut device = [0u16; 1024];
        // SAFETY: The first two drive characters and NUL identify the DOS device.
        let letter = [drive[0], drive[1], 0];
        if unsafe { QueryDosDeviceW(letter.as_ptr(), device.as_mut_ptr(), device.len() as u32) }
            == 0
            || !device.starts_with(&"\\Device\\".encode_utf16().collect::<Vec<_>>())
        {
            return Err(Error::UnsafeRuntimeLocation);
        }
        let parents: Vec<_> = canonical.ancestors().filter(|p| p.has_root()).collect();
        for parent in parents.into_iter().rev() {
            self.check(
                parent,
                if parent == canonical {
                    MODIFY
                } else {
                    ANCESTOR
                },
            )?;
        }
        Ok(())
    }

    pub(super) fn tree(&self, directory: &Path) -> Result<()> {
        self.location(directory)?;
        let mut pending = vec![fs::canonicalize(directory)?];
        while let Some(directory) = pending.pop() {
            for entry in fs::read_dir(directory)? {
                let path = entry?.path();
                if self.check(&path, MODIFY)?.is_dir() {
                    pending.push(path);
                }
            }
        }
        Ok(())
    }

    fn trusted(&self, sid: PSID) -> bool {
        // SAFETY: The token buffer and descriptor that supplied the SIDs are live.
        unsafe {
            let user = (*self.user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
            !sid.is_null()
                && (EqualSid(sid, user) != 0
                    || EqualSid(sid, self.installer.0) != 0
                    || IsWellKnownSid(sid, WinLocalSystemSid) != 0
                    || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0)
        }
    }

    fn check(&self, path: &Path, forbidden: u32) -> Result<fs::Metadata> {
        let metadata = fs::symlink_metadata(path)?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(Error::UnsafeRuntimeLocation);
        }
        let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut owner = null_mut();
        let mut dacl: *mut ACL = null_mut();
        let mut descriptor = null_mut();
        // SAFETY: Path is terminated and all output slots are writable.
        let code = unsafe {
            GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                &mut dacl,
                null_mut(),
                &mut descriptor,
            )
        };
        if code != 0 {
            return Err(Error::UnsafeRuntimeLocation);
        }
        let _descriptor = Local(descriptor);
        if dacl.is_null() || !self.trusted(owner) {
            return Err(Error::UnsafeRuntimeLocation);
        }
        // SAFETY: The ACL and ACEs are owned by the live returned descriptor.
        for index in 0..u32::from(unsafe { (*dacl).AceCount }) {
            let mut ace = null_mut();
            if unsafe { GetAce(dacl, index, &mut ace) } == 0 {
                return Err(Error::UnsafeRuntimeLocation);
            }
            let header = unsafe { &*ace.cast::<ACE_HEADER>() };
            if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 || header.AceType == 1 {
                continue;
            }
            if header.AceType != 0 || usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>()
            {
                return Err(Error::UnsafeRuntimeLocation);
            }
            let ace = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
            if ace.Mask & forbidden != 0
                && !self.trusted((&raw const ace.SidStart).cast_mut().cast())
            {
                return Err(Error::UnsafeRuntimeLocation);
            }
        }
        Ok(metadata)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn rejects_write_grants_to_other_accounts_on_ancestors_and_files() {
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let fixture =
            Fixture(std::env::temp_dir().join(format!("wepelocal-acl-{}", uuid::Uuid::new_v4())));
        let runtime = fixture.0.join("runtime");
        let dll = runtime.join("fixture.dll");
        fs::create_dir_all(&runtime).unwrap();
        fs::write(&dll, b"fixture").unwrap();
        let acl = RuntimeAcl::new().unwrap();
        acl.tree(&runtime).unwrap();
        let icacls =
            Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32/icacls.exe");
        for (path, rights) in [(&dll, "*S-1-1-0:(W)"), (&fixture.0, "*S-1-1-0:(DC)")] {
            assert!(
                Command::new(&icacls)
                    .arg(path)
                    .args(["/grant", rights])
                    .stdout(Stdio::null())
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(matches!(
                acl.tree(&runtime),
                Err(Error::UnsafeRuntimeLocation)
            ));
            assert!(
                Command::new(&icacls)
                    .arg(path)
                    .args(["/remove:g", "*S-1-1-0"])
                    .stdout(Stdio::null())
                    .status()
                    .unwrap()
                    .success()
            );
            acl.tree(&runtime).unwrap();
        }
    }
}
