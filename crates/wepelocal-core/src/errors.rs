#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("E_IO: {0}")]
    Io(#[from] std::io::Error),
    #[error("E_STATE_INVALID: JSON does not match the expected schema")]
    Json(#[from] serde_json::Error),
    #[error("E_STATE_INVALID: {0}")]
    Invalid(&'static str),
    #[error("E_SCHEMA_UNSUPPORTED: stored version {0}")]
    Schema(u64),
    #[error("E_SITE_NOT_FOUND")]
    NotFound,
    #[error("E_DOWNLOAD: HTTPS transfer failed (curl exit {0:?})")]
    Download(Option<i32>),
    #[error("E_DOWNLOAD_HASH: artifact size or SHA-256 does not match the manifest")]
    DownloadIntegrity,
    #[error(
        "E_RUNTIME_UNSAFE_LOCATION: use a local Windows folder that other accounts cannot modify"
    )]
    UnsafeRuntimeLocation,
    #[error("E_RUNTIME_MISSING: runtime is unavailable")]
    RuntimeMissing,
    #[error("E_OPERATION_UNAVAILABLE: process supervision is not active")]
    SupervisorUnavailable,
}

pub type Result<T> = std::result::Result<T, Error>;
