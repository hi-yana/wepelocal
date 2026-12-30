use std::{
    ffi::OsString,
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
};

use wepelocal_core::runtime::RuntimeStore;
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

use super::Error;

pub struct DatabaseRuntime {
    data_root: PathBuf,
    runtime_root: PathBuf,
}

impl DatabaseRuntime {
    /// Resolve the installed pin without downloading or modifying the runtime.
    pub fn discover(data_root: PathBuf) -> Result<Self, Error> {
        option_path(&data_root)?;
        let runtime_root = RuntimeStore::new(data_root.clone())
            .and_then(|store| store.installed("mariadb"))
            .map_err(Error::Runtime)?;
        Ok(Self {
            data_root,
            runtime_root,
        })
    }

    pub fn root(&self) -> &Path {
        &self.runtime_root
    }

    /// Read-only preflight for first initialization. This is not an exclusive
    /// claim on the paths; execution must revalidate them under the root lock.
    pub fn plan_offline_bootstrap(&self) -> Result<OfflineBootstrapPlan, Error> {
        let parent = self.data_root.join("data");
        match fs::symlink_metadata(&parent) {
            Ok(info)
                if !info.is_dir() || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 =>
            {
                return Err(Error::UnsafeDataParent);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::InspectBootstrapPath(error)),
        }
        let datadir = parent.join("mariadb");
        let defaults = parent.join("mariadb-bootstrap.ini");
        require_absent(&datadir)?;
        require_absent(&defaults)?;
        OfflineBootstrapPlan::new(&self.runtime_root, datadir, defaults)
    }
}

/// Credential-free inputs for the offline steps proven by the runtime spike.
/// The plan does not create the datadir or the option file and cannot start a
/// listener. In particular it must not be executed with the current inherited
/// environment or without secured bootstrap stdin and private file creation.
pub struct OfflineBootstrapPlan {
    pub installer: PathBuf,
    pub server: PathBuf,
    pub cwd: PathBuf,
    pub datadir: PathBuf,
    pub defaults: PathBuf,
    pub installer_args: [OsString; 2],
    pub bootstrap_args: [OsString; 3],
    pub defaults_content: String,
}

impl OfflineBootstrapPlan {
    fn new(runtime: &Path, datadir: PathBuf, defaults: PathBuf) -> Result<Self, Error> {
        let basedir_option = option_path(runtime)?;
        let datadir_option = option_path(&datadir)?;
        let defaults_content = format!(
            "[mariadbd]\nbasedir=\"{basedir_option}\"\ndatadir=\"{datadir_option}\"\nskip-networking\n"
        );
        Ok(Self {
            installer: runtime.join("bin").join("mariadb-install-db.exe"),
            server: runtime.join("bin").join("mariadbd.exe"),
            cwd: runtime.to_owned(),
            installer_args: [path_arg("--datadir=", &datadir), "--skip-networking".into()],
            bootstrap_args: [
                path_arg("--defaults-file=", &defaults),
                "--bootstrap".into(),
                "--skip-networking".into(),
            ],
            datadir,
            defaults,
            defaults_content,
        })
    }
}

fn require_absent(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(Error::BootstrapPathExists),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::InspectBootstrapPath(error)),
    }
}

pub(super) fn path_arg(key: &str, path: &Path) -> OsString {
    let mut arg = OsString::from(key);
    arg.push(path);
    arg
}

pub(crate) fn option_path(path: &Path) -> Result<String, Error> {
    let mut components = path.components();
    if !matches!(components.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        || components.next() != Some(Component::RootDir)
        || components.any(|part| match part {
            Component::Normal(name) => !name.to_str().is_some_and(|name| {
                !name.ends_with([' ', '.'])
                    && !name.contains([':', '"', '#', ';', '!', '*', '?', '<', '>', '|'])
                    && !name.chars().any(char::is_control)
            }),
            _ => true,
        })
    {
        return Err(Error::UnsupportedPath);
    }
    // Forward slashes avoid option-file backslash escapes. The spike tested
    // ASCII option files; native Unicode-path handling remains a Windows gate.
    let text = path
        .to_str()
        .filter(|text| text.is_ascii())
        .ok_or(Error::UnsupportedPath)?;
    Ok(text.replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_keeps_paths_structured_and_bootstrap_offline() {
        let runtime = Path::new(r"C:\Portable Root\runtime\mariadb\11.4.14");
        let datadir = PathBuf::from(r"C:\Portable Root\data\mariadb");
        let defaults = PathBuf::from(r"C:\Portable Root\data\mariadb-bootstrap.ini");
        let plan = OfflineBootstrapPlan::new(runtime, datadir, defaults).unwrap();
        assert_eq!(
            plan.installer_args,
            [
                r"--datadir=C:\Portable Root\data\mariadb",
                "--skip-networking"
            ]
        );
        assert_eq!(
            plan.bootstrap_args,
            [
                r"--defaults-file=C:\Portable Root\data\mariadb-bootstrap.ini",
                "--bootstrap",
                "--skip-networking"
            ]
        );
        assert_eq!(
            plan.defaults_content,
            "[mariadbd]\nbasedir=\"C:/Portable Root/runtime/mariadb/11.4.14\"\n\
             datadir=\"C:/Portable Root/data/mariadb\"\nskip-networking\n"
        );
    }

    #[test]
    fn rejects_ambiguous_or_injectable_option_paths() {
        for path in [
            r"relative",
            r"C:drive-relative",
            r"\\server\share\mariadb",
            r"\\?\C:\mariadb",
            r"C:\root\..\mariadb",
            r"C:\root\name:stream",
            r"C:\root\trailing. ",
            "C:\\root\\quote\"",
            "C:\\root\\newline\nport=1",
            "C:\\root\\é",
        ] {
            assert!(matches!(
                option_path(Path::new(path)),
                Err(Error::UnsupportedPath)
            ));
        }
    }
}
