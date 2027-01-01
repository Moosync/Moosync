use database::sync::{KIND_HISTORY, KIND_PLAYLIST, KIND_PREFERENCE};
use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;
pub const APP_TAG: &str = "moosync-lan-sync";

/// Handshake message sent in the clear before encryption starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientHello {
    pub app: String,
    pub version: u32,
    pub mode: HandshakeMode,
    pub device_id: String,
    pub target_id: String,
    pub nonce: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerHello {
    pub version: u32,
    pub accepted: bool,
    pub device_id: String,
    pub nonce: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandshakeMode {
    Pair,
    Session,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Playlist,
    History,
    Preference,
}

impl EntityKind {
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn as_db(self) -> &'static str {
        match self {
            EntityKind::Playlist => KIND_PLAYLIST,
            EntityKind::History => KIND_HISTORY,
            EntityKind::Preference => KIND_PREFERENCE,
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            KIND_PLAYLIST => Some(EntityKind::Playlist),
            KIND_HISTORY => Some(EntityKind::History),
            KIND_PREFERENCE => Some(EntityKind::Preference),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EntityKey {
    pub kind: EntityKind,
    pub id: String,
}

/// Describes one changed entity without its content, so devices can decide
/// what actually needs to be transferred.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestEntry {
    pub key: EntityKey,
    pub updated_at: i64,
    pub deleted: bool,
    pub hash: String,
    pub size: u64,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncItem {
    pub key: EntityKey,
    pub updated_at: i64,
    pub deleted: bool,
    pub payload: Option<Payload>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Payload {
    Playlist(PlaylistPayload),
    History(HistoryPayload),
    Preference(PreferencePayload),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaylistPayload {
    #[serde(with = "b64")]
    pub playlist: Vec<u8>,
    pub entries: Vec<PlaylistEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaylistEntry {
    pub position: i64,
    #[serde(with = "b64")]
    pub song: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryPayload {
    pub song_id: String,
    pub started_at: i64,
    pub listened_seconds: f64,
    pub song_duration: Option<f64>,
    pub completed: bool,
    pub skipped: bool,
    pub replayed: bool,
    pub playback_origin: Option<String>,
    #[serde(with = "b64_opt")]
    pub song_data: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreferencePayload {
    pub secure: bool,
    #[serde(with = "b64")]
    pub value: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueuePayload {
    pub songs: Vec<QueueSong>,
    #[serde(default)]
    pub autoplay_songs: Vec<QueueSong>,
    pub current_idx: u64,
    pub position_ms: u64,
    pub is_playing: bool,
    pub repeat_mode: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueSong {
    #[serde(with = "b64")]
    pub song: Vec<u8>,
}

/// Messages exchanged over the encrypted channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Hello {
        device_id: String,
        device_name: String,
    },
    PairRequest {
        device_id: String,
        device_name: String,
        #[serde(default)]
        port: Option<u16>,
    },
    PairAccept {
        device_id: String,
        device_name: String,
        key: String,
    },
    SyncStart {
        manifest: Vec<ManifestEntry>,
        max_seq: i64,
    },
    SyncManifest {
        manifest: Vec<ManifestEntry>,
        max_seq: i64,
    },
    Blocking {
        active: bool,
        total_items: u64,
    },
    Fetch {
        keys: Vec<EntityKey>,
    },
    Items {
        items: Vec<SyncItem>,
        last: bool,
    },
    Commit {
        initiator_seq: i64,
        responder_seq: i64,
    },
    CommitAck {
        max_seq: i64,
    },
    QueueTransfer {
        queue: QueuePayload,
    },
    QueueAck {
        applied: bool,
    },
    Abort {
        reason: String,
    },
}

mod b64 {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer};

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let encoded = String::deserialize(deserializer)?;
        STANDARD
            .decode(encoded.as_bytes())
            .map_err(serde::de::Error::custom)
    }
}

mod b64_opt {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer};

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn serialize<S: Serializer>(
        bytes: &Option<Vec<u8>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match bytes {
            Some(bytes) => serializer.serialize_some(&STANDARD.encode(bytes)),
            None => serializer.serialize_none(),
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Vec<u8>>, D::Error> {
        let encoded = Option::<String>::deserialize(deserializer)?;
        encoded
            .map(|value| STANDARD.decode(value.as_bytes()))
            .transpose()
            .map_err(serde::de::Error::custom)
    }
}
