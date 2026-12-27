use std::io;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum UpdaterError {
    #[error("Auto-update is not supported for this installation: {0}")]
    UnsupportedInstall(String),

    #[error("Invalid version string: {0}")]
    InvalidVersion(String),

    #[error("Network error while checking or downloading update: {0}")]
    Network(String),

    #[error("GitHub API rate limit exceeded")]
    RateLimited,

    #[error("Release manifest signature (latest.json.asc) is missing")]
    MissingSignature,

    #[error("Invalid release manifest signature: {0}")]
    InvalidSignature(String),

    #[error("Failed to parse release manifest: {0}")]
    ManifestParse(String),

    #[error("No release asset available for platform '{0}'")]
    PlatformAssetMissing(String),

    #[error("Invalid or untrusted update download URL: {0}")]
    InvalidAssetUrl(String),

    #[error("Downloaded update SHA-256 mismatch: expected {expected}, got {actual}")]
    HashMismatch { expected: String, actual: String },

    #[error("Downloaded update size mismatch: expected {expected} bytes, got {actual} bytes")]
    SizeMismatch { expected: u64, actual: u64 },

    #[error("Update download cancelled")]
    Cancelled,

    #[error("An update operation is already in progress")]
    AlreadyInProgress,

    #[error("Failed to install update: {0}")]
    InstallFailed(String),

    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}
