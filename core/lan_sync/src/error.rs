use database::error::DatabaseError;
use preferences::error::PreferencesError;
use tokio::time::error::Elapsed;

#[derive(Debug, thiserror::Error)]
pub enum LanSyncError {
    #[error("Network error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Malformed message: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Database error: {0}")]
    Database(#[from] DatabaseError),

    #[error("Preferences error: {0}")]
    Preferences(#[from] PreferencesError),

    #[error("Encryption failed")]
    Crypto,

    #[error("Protocol error: {0}")]
    Protocol(String),

    #[error("Invalid pairing link: {0}")]
    InvalidLink(String),

    #[error("Address {0} is not on the local network")]
    NotLocal(String),

    #[error("Timed out")]
    Timeout,

    #[error("Device is not paired")]
    NotPaired,

    #[error("Device is offline")]
    Offline,

    #[error("Another sync is already in progress")]
    Busy,

    #[error("Rejected by peer: {0}")]
    Rejected(String),

    #[error("Sync cancelled")]
    Cancelled,

    #[error("LAN sync is disabled")]
    Disabled,

    #[error("QR code error: {0}")]
    Qr(String),
}

impl From<Elapsed> for LanSyncError {
    #[tracing::instrument(level = "trace", skip_all)]
    fn from(_: Elapsed) -> Self { LanSyncError::Timeout }
}
