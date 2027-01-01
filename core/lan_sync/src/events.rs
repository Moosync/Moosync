use tokio::sync::oneshot;

use crate::merge::ConflictChoice;

/// Notifications for the UI.
#[derive(Debug, Clone, PartialEq)]
pub enum LanSyncEvent {
    /// Paired devices, their online state or the service state changed.
    PeersChanged,
    /// A sync large enough to block the app started. The UI shows a modal
    /// that cannot be dismissed until `BlockingFinished`.
    BlockingStarted {
        peer_name: String,
        total_items: u64,
    },
    Progress {
        done: u64,
        total: u64,
    },
    BlockingFinished,
    Paired {
        peer_name: String,
    },
    SyncFinished {
        peer_name: String,
        received: u64,
        sent: u64,
    },
    SyncFailed {
        peer_name: String,
        reason: String,
    },
    QueueReceived {
        peer_name: String,
        songs: usize,
    },
    QueueSent {
        peer_name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictInfo {
    pub label: String,
    pub local_updated_at: i64,
    pub remote_updated_at: i64,
    pub local_deleted: bool,
    pub remote_deleted: bool,
}

/// Both devices changed the same items at about the same time. The UI must
/// answer through `reply` with one choice per conflict, or `None` to cancel
/// the sync (nothing is changed and it will be retried later).
#[derive(Debug)]
pub struct ConflictPrompt {
    pub peer_name: String,
    pub conflicts: Vec<ConflictInfo>,
    pub reply: oneshot::Sender<Option<Vec<ConflictChoice>>>,
}

/// Snapshot of a paired device for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
    pub peer_id: String,
    pub name: String,
    pub online: bool,
    pub address: Option<String>,
    pub last_sync_at: Option<i64>,
    pub pending_changes: i64,
}
