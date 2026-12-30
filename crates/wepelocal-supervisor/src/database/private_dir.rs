use std::{io, os::windows::ffi::OsStrExt, path::Path};

use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;

use crate::pipe::security::private_directory_descriptor;

pub(crate) fn create_private_dir(path: &Path) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "private directory must be absolute",
        ));
    }
    let mut path: Vec<_> = path.as_os_str().encode_wide().collect();
    if path.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid private directory path",
        ));
    }
    path.push(0);
    let descriptor = private_directory_descriptor().map_err(io::Error::other)?;
    let attrs = descriptor.attributes();
    // SAFETY: The terminated path and allocated security descriptor stay live through the call.
    if unsafe { CreateDirectoryW(path.as_ptr(), &attrs) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_directory_never_replaces_an_existing_path() {
        let dir = std::env::temp_dir().join(format!("wepelocal-private-{}", uuid::Uuid::new_v4()));
        create_private_dir(&dir).unwrap();
        crate::pipe::security::verify_private_directory(&dir).unwrap();
        assert_eq!(
            create_private_dir(&dir).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        std::fs::remove_dir(dir).unwrap();
    }
}
