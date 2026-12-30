//! Private, job-owned MariaDB lifecycle for a single data root.

pub(crate) mod bootstrap;
mod credential;
mod lifecycle;
pub(crate) mod private_dir;
mod site;

pub use bootstrap::{DatabaseRuntime, OfflineBootstrapPlan};
pub use credential::SealedAdminCredential;
pub(crate) use credential::random_hex;
pub use lifecycle::SharedDatabase;
pub use site::SiteDatabase;

use std::{fmt, io};

#[derive(Debug)]
pub(crate) struct RecoveryRequired;

impl fmt::Display for RecoveryRequired {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("E_DB_RECOVERY_REQUIRED: previous shutdown was not confirmed")
    }
}

impl std::error::Error for RecoveryRequired {}

#[derive(Debug)]
pub enum Error {
    Runtime(wepelocal_core::errors::Error),
    UnsupportedPath,
    UnsafeDataParent,
    BootstrapPathExists,
    InspectBootstrapPath(io::Error),
    Random(i32),
    Dpapi { operation: &'static str, code: u32 },
    InvalidCredentialBlob,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Runtime(_) => f.write_str("MariaDB runtime discovery failed"),
            Self::UnsupportedPath => f.write_str("unsupported MariaDB bootstrap path"),
            Self::UnsafeDataParent => f.write_str("unsafe MariaDB bootstrap parent directory"),
            Self::BootstrapPathExists => f.write_str("MariaDB bootstrap path already exists"),
            Self::InspectBootstrapPath(_) => {
                f.write_str("could not inspect MariaDB bootstrap paths")
            }
            Self::Random(status) => write!(f, "system RNG failed (NTSTATUS {status:#010x})"),
            Self::Dpapi { operation, code } => write!(f, "{operation} failed (Win32 {code})"),
            Self::InvalidCredentialBlob => f.write_str("invalid sealed MariaDB credential"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Runtime(error) => Some(error),
            Self::InspectBootstrapPath(error) => Some(error),
            _ => None,
        }
    }
}
