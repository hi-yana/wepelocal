use std::{
    fs::{self, OpenOptions},
    io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use uuid::Uuid;
use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};

use crate::{
    errors::{Error, Result},
    storage::safely_located,
};

use super::{Artifact, Manifest};

pub struct RuntimeCache {
    dir: PathBuf,
}

struct Partial(PathBuf);
impl Drop for Partial {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl RuntimeCache {
    pub fn new(root: &Path) -> Result<Self> {
        if !root.is_absolute() {
            return Err(Error::Invalid("cache root must be absolute"));
        }
        let dir = root.join("cache/downloads");
        safely_located(&dir)?;
        Ok(Self { dir })
    }

    /// Explicitly fetches a pinned artifact, or returns an already verified local cache hit.
    pub fn fetch(&self, id: &str) -> Result<PathBuf> {
        let manifest = Manifest::builtin()?;
        let artifact = manifest.find(id)?;
        self.fetch_artifact(artifact)
    }

    /// Resolves a verified cache entry without network access.
    pub fn cached(&self, id: &str) -> Result<PathBuf> {
        let manifest = Manifest::builtin()?;
        let artifact = manifest.find(id)?;
        self.cached_artifact(artifact, self.destination(artifact)?)
    }

    fn cached_artifact(&self, artifact: &Artifact, dest: PathBuf) -> Result<PathBuf> {
        match fs::symlink_metadata(&dest) {
            Ok(_) => {
                safely_located(&dest)?;
                artifact.verify_file(&dest)?;
                Ok(dest)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let exe = std::env::current_exe()?;
                let parent = exe.parent().ok_or(Error::RuntimeMissing)?;
                let package = parent
                    .join("resources/packages")
                    .join(dest.file_name().ok_or(Error::RuntimeMissing)?);
                safely_located(&package)?;
                if !package.try_exists()? {
                    return Err(Error::RuntimeMissing);
                }
                artifact.verify_file(&package)?;
                Ok(package)
            }
            Err(err) => Err(err.into()),
        }
    }

    fn destination(&self, artifact: &Artifact) -> Result<PathBuf> {
        let name = artifact
            .url
            .rsplit('/')
            .next()
            .ok_or(Error::Invalid("artifact filename unavailable"))?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            || name.ends_with('.')
        {
            return Err(Error::Invalid("unsafe artifact filename"));
        }
        Ok(self.dir.join(name))
    }

    fn fetch_artifact(&self, artifact: &Artifact) -> Result<PathBuf> {
        let dest = self.destination(artifact)?;
        match self.cached_artifact(artifact, dest.clone()) {
            Ok(dest) => return Ok(dest),
            Err(Error::RuntimeMissing) => {}
            Err(err) => return Err(err),
        }
        fs::create_dir_all(&self.dir)?;
        let partial_path = self.dir.join(format!(".{}.part", Uuid::new_v4()));
        let output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&partial_path)?;
        let partial = Partial(partial_path);
        let windows = std::env::var_os("SystemRoot").ok_or(Error::RuntimeMissing)?;
        let curl = PathBuf::from(windows).join("System32/curl.exe");
        if !curl.is_absolute() {
            return Err(Error::RuntimeMissing);
        }
        let maximum = artifact.size.to_string();
        let status = Command::new(curl)
            .args([
                "--disable",
                "--fail",
                "--silent",
                "--location",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--max-redirs",
                "4",
                "--max-time",
                "300",
                "--connect-timeout",
                "15",
                "--max-filesize",
                maximum.as_str(),
                "--",
                artifact.url.as_str(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::from(output))
            .stderr(Stdio::null())
            .status()?;
        if !status.success() {
            return Err(Error::Download(status.code()));
        }
        artifact.verify_file(&partial.0)?;
        OpenOptions::new()
            .write(true)
            .open(&partial.0)?
            .sync_all()?;
        match publish_without_replace(&partial.0, &dest) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                safely_located(&dest)?;
                artifact.verify_file(&dest)?;
            }
            Err(err) => return Err(err.into()),
        }
        Ok(dest)
    }
}

pub(crate) fn publish_without_replace(from: &Path, to: &Path) -> io::Result<()> {
    let from: Vec<_> = from.as_os_str().encode_wide().chain([0]).collect();
    let to: Vec<_> = to.as_os_str().encode_wide().chain([0]).collect();
    if from[..from.len() - 1].contains(&0) || to[..to.len() - 1].contains(&0) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    // The NUL-terminated buffers outlive the call. No replace flag is supplied.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn publishing_preserves_an_existing_target() {
        let parent = std::env::temp_dir().join(format!("wepelocal-cache-test-{}", Uuid::new_v4()));
        fs::create_dir(&parent).unwrap();
        let src = parent.join("staged");
        let dest = parent.join("published");
        fs::write(&src, b"new").unwrap();
        fs::write(&dest, b"existing").unwrap();
        assert_eq!(
            publish_without_replace(&src, &dest).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&dest).unwrap(), b"existing");
        let fresh = parent.join("fresh");
        publish_without_replace(&src, &fresh).unwrap();
        assert_eq!(fs::read(&fresh).unwrap(), b"new");
        fs::remove_dir_all(parent).unwrap();
    }
}
