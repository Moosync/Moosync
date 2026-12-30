//! Reads local changes into transferable form and applies changes received
//! from other devices.

use std::{
    collections::{HashMap, HashSet},
    slice,
    sync::{Arc, Mutex, Weak},
    time::{SystemTime, UNIX_EPOCH},
};

use database::{
    Database,
    sync::{HistoryRow, LocalSongQuery, SyncLogEntry},
};
use preferences::{
    PreferenceConfig,
    keys::{PreferencePlatform, preference_platform},
    preferences::SyncPreferenceValue,
};
use prost::Message as ProstMessage;
use songs_proto::moosync::types::{
    GetSongOptions, InnerSong, PlaybackSource, Playlist, SearchableSong, Song, SongType,
};
use tokio::runtime::Handle;
use tracing::Instrument;
use types::{
    recommendations::{playback_source_from_str, playback_source_to_str},
    subscription::CancelHandle,
};

use crate::{
    crypto::fingerprint,
    error::LanSyncError,
    protocol::{
        EntityKey, EntityKind, HistoryPayload, ManifestEntry, Payload, PlaylistEntry,
        PlaylistPayload, PreferencePayload, SyncItem,
    },
};

const DELETED_HASH: &str = "deleted";

/// Preferences that describe this particular device (paths, startup and
/// window behaviour, logging, cache sizes) and must never be copied.
const DEVICE_SPECIFIC_KEYS: &[&str] = &[
    "music_paths",
    "exclude_music_paths",
    "scan_threads",
    "scan_interval",
    "thumbnail_path",
    "artwork_path",
    "auto_startup",
    "minimize_to_tray",
    "custom_titlebar",
    "tracy_profiling",
    "disable_audio_cache",
    "active_theme_id",
    "recommendation_extension_provisioned",
    "playlist_cache_extension_provisioned",
];
const DEVICE_SPECIFIC_PREFIXES: &[&str] = &["lan_sync.", "log_", "cache_max_size_"];

#[tracing::instrument(level = "trace", skip_all)]
pub fn is_syncable_preference(key: &str) -> bool {
    if DEVICE_SPECIFIC_KEYS.contains(&key) {
        return false;
    }
    if DEVICE_SPECIFIC_PREFIXES
        .iter()
        .any(|prefix| key.starts_with(prefix))
    {
        return false;
    }
    preference_platform(key) == PreferencePlatform::All
}

/// Reads the playback source sent by a peer, folding labels only older app
/// versions send into their closest current source.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn source_from_peer(origin: Option<&str>) -> PlaybackSource {
    match origin {
        Some("genre" | "all_songs" | "song_radio") => PlaybackSource::Manual,
        Some(origin) => playback_source_from_str(origin),
        None => PlaybackSource::Unknown,
    }
}

#[tracing::instrument(level = "trace", skip_all)]
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or_default()
}

#[tracing::instrument(level = "trace", skip_all)]
fn duration_ms(inner: &InnerSong) -> Option<i64> {
    inner
        .duration
        .as_ref()
        .map(|duration| duration.seconds * 1000 + i64::from(duration.nanos) / 1_000_000)
}

#[tracing::instrument(level = "trace", skip_all)]
fn is_local_song(inner: &InnerSong) -> bool { inner.r#type == SongType::Local as i32 }

/// Identity of a song that is stable across devices. Local files get
/// different library ids on each device, so they are identified by their
/// content hash, or by title and duration.
#[tracing::instrument(level = "trace", skip_all)]
pub fn song_key(song: &Song) -> String {
    let Some(inner) = song.song.as_ref() else {
        return String::new();
    };
    if !is_local_song(inner) {
        return format!("id:{}", inner.id.as_deref().unwrap_or_default());
    }
    if let Some(hash) = inner.hash.as_deref().filter(|hash| !hash.is_empty()) {
        return format!("hash:{hash}");
    }
    format!(
        "title:{}|{}",
        inner.title.as_deref().unwrap_or_default().to_lowercase(),
        duration_ms(inner).unwrap_or_default() / 1000
    )
}

#[tracing::instrument(level = "trace", skip_all)]
fn local_query(inner: &InnerSong) -> LocalSongQuery {
    LocalSongQuery {
        id: inner.id.clone(),
        hash: inner.hash.clone().filter(|hash| !hash.is_empty()),
        title: inner.title.clone().filter(|title| !title.is_empty()),
        duration_ms: duration_ms(inner),
    }
}

/// Cover art that is a local file path is meaningless on another device.
#[tracing::instrument(level = "trace", skip_all)]
fn keep_remote_cover(cover: &mut Option<String>) {
    let keep = cover
        .as_deref()
        .is_some_and(|path| path.starts_with("http://") || path.starts_with("https://"));
    if !keep {
        *cover = None;
    }
}

/// Strips machine-local cover cache paths from a song before sending it to
/// another device so peers fetch covers over the network instead of storing
/// dead paths.
#[tracing::instrument(level = "trace", skip_all)]
fn portable_song(mut song: Song) -> Song {
    if let Some(inner) = song.song.as_mut() {
        keep_remote_cover(&mut inner.song_cover_path_high);
        keep_remote_cover(&mut inner.song_cover_path_low);
    }
    if let Some(album) = song.album.as_mut() {
        keep_remote_cover(&mut album.album_coverpath_high);
        keep_remote_cover(&mut album.album_coverpath_low);
    }
    for artist in &mut song.artists {
        keep_remote_cover(&mut artist.artist_coverpath);
    }
    song
}

/// Cover art that is a local file path is meaningless on another device.
#[tracing::instrument(level = "trace", skip_all)]
fn portable_playlist(mut playlist: Playlist) -> Playlist {
    keep_remote_cover(&mut playlist.playlist_coverpath);
    playlist.playlist_path = None;
    playlist
}

struct PlaylistSnapshot {
    playlist: Playlist,
    songs: Vec<Vec<u8>>,
    keys: Vec<String>,
}

impl PlaylistSnapshot {
    #[tracing::instrument(level = "trace", skip_all)]
    fn hash(&self) -> String {
        let mut parts: Vec<&[u8]> = vec![
            self.playlist.playlist_name.as_bytes(),
            self.playlist
                .playlist_desc
                .as_deref()
                .unwrap_or_default()
                .as_bytes(),
            self.playlist.icon.as_deref().unwrap_or_default().as_bytes(),
        ];
        parts.extend(self.keys.iter().map(|key| key.as_bytes()));
        fingerprint(&parts)
    }
}

enum EntryResolution {
    Resolved(i64, String),
    Unresolved(i64, Vec<u8>),
    Insert(i64, Vec<u8>, Box<Song>),
    Skip,
}

struct ResolvedEntries {
    songs: Vec<(i64, String)>,
    unresolved: Vec<(i64, Vec<u8>)>,
}

#[derive(Clone)]
pub struct SyncStore {
    db: Arc<Database>,
    prefs: Arc<PreferenceConfig>,
    suppressed: Arc<Mutex<HashSet<String>>>,
}

impl SyncStore {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(db: Arc<Database>, prefs: Arc<PreferenceConfig>) -> Self {
        Self {
            db,
            prefs,
            suppressed: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn db(&self) -> &Arc<Database> { &self.db }

    /// Records every local preference change in the sync log. Changes written
    /// by sync itself are skipped (they are logged with the remote metadata).
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn track_preferences(&self, runtime: Handle) -> CancelHandle {
        let db = Arc::downgrade(&self.db);
        let prefs: Weak<PreferenceConfig> = Arc::downgrade(&self.prefs);
        let suppressed = Arc::clone(&self.suppressed);
        self.prefs.on_preference_changed.listen(move |key: String| {
            if !is_syncable_preference(&key) || suppressed.lock().unwrap().contains(&key) {
                return;
            }
            let (Some(db), Some(prefs)) = (db.upgrade(), prefs.upgrade()) else {
                return;
            };
            let deleted = prefs.get(&key).is_none();
            runtime.spawn(
                async move {
                    if let Err(err) = db
                        .sync
                        .record_local_change(EntityKind::Preference.as_db(), &key, deleted)
                        .await
                    {
                        tracing::error!("Failed to record preference change: {:?}", err);
                    }
                }
                .in_current_span(),
            );
        })
    }

    /// Adds settings that existed before LAN sync was installed to the change
    /// log, so they are offered to paired devices too.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn backfill_preferences(&self) -> Result<(), LanSyncError> {
        for key in self.prefs.keys() {
            if is_syncable_preference(&key) {
                self.db
                    .sync
                    .record_backfill(EntityKind::Preference.as_db(), &key)
                    .await?;
            }
        }
        Ok(())
    }

    // Outgoing -------------------------------------------------------------

    /// Everything changed here since `peer_id` last synced, plus the sequence
    /// number to store as that peer's watermark once the sync completes.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn manifest_for(
        &self,
        peer_id: &str,
        sent_seq: i64,
    ) -> Result<(Vec<ManifestEntry>, i64), LanSyncError> {
        let max_seq = self.db.sync.max_seq().await?;
        let pending = self.db.sync.pending_for_peer(peer_id, sent_seq).await?;
        let mut manifest = Vec::with_capacity(pending.len());
        for entry in &pending {
            if let Some(item) = self.manifest_entry(entry).await? {
                manifest.push(item);
            }
        }
        Ok((manifest, max_seq.max(sent_seq)))
    }

    #[tracing::instrument(level = "trace", skip_all)]
    async fn manifest_entry(
        &self,
        entry: &SyncLogEntry,
    ) -> Result<Option<ManifestEntry>, LanSyncError> {
        let Some(kind) = EntityKind::from_db(&entry.kind) else {
            tracing::warn!("Unknown sync entity kind {}", entry.kind);
            return Ok(None);
        };
        let key = EntityKey {
            kind,
            id: entry.entity_id.clone(),
        };
        let size = self.db.sync.estimate_size(slice::from_ref(entry)).await?;
        let described = match kind {
            EntityKind::Playlist => self.describe_playlist(entry).await?,
            EntityKind::History => Some((
                "Listening history".to_string(),
                entry.entity_id.clone(),
                false,
            )),
            EntityKind::Preference => self.describe_preference(entry),
        };
        Ok(described.map(|(label, hash, deleted)| ManifestEntry {
            key,
            updated_at: entry.updated_at,
            deleted,
            hash,
            size,
            label,
        }))
    }

    #[tracing::instrument(level = "trace", skip_all)]
    async fn describe_playlist(
        &self,
        entry: &SyncLogEntry,
    ) -> Result<Option<(String, String, bool)>, LanSyncError> {
        if entry.deleted {
            return Ok(Some((
                format!("Deleted playlist ({})", entry.entity_id),
                DELETED_HASH.to_string(),
                true,
            )));
        }
        Ok(Some(
            match self.playlist_snapshot(&entry.entity_id).await? {
                Some(snapshot) => (
                    format!("Playlist \"{}\"", snapshot.playlist.playlist_name),
                    snapshot.hash(),
                    false,
                ),
                None => (
                    format!("Deleted playlist ({})", entry.entity_id),
                    DELETED_HASH.to_string(),
                    true,
                ),
            },
        ))
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn describe_preference(&self, entry: &SyncLogEntry) -> Option<(String, String, bool)> {
        if !is_syncable_preference(&entry.entity_id) {
            return None;
        }
        let label = format!("Setting \"{}\"", entry.entity_id);
        match self.prefs.read_for_sync(&entry.entity_id) {
            Some(value) => {
                let flag = [u8::from(value.secure)];
                Some((label, fingerprint(&[&flag, &value.bytes]), false))
            }
            None => Some((label, DELETED_HASH.to_string(), true)),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn playlist_snapshot(
        &self,
        playlist_id: &str,
    ) -> Result<Option<PlaylistSnapshot>, LanSyncError> {
        let Some(playlist) = self.db.sync.get_playlist(playlist_id).await? else {
            return Ok(None);
        };
        let ordered_ids = self.db.sync.playlist_song_ids(playlist_id).await?;
        let mut by_id: HashMap<String, Song> = self
            .db
            .get_playlist_songs(playlist_id)
            .await?
            .into_iter()
            .filter_map(|song| {
                let id = song.song.as_ref()?.id.clone()?;
                Some((id, song))
            })
            .collect();

        let mut songs: Vec<Song> = ordered_ids
            .iter()
            .filter_map(|id| by_id.remove(id))
            .collect();
        for (position, bytes) in self.db.sync.unresolved_entries(playlist_id).await? {
            match Song::decode(bytes.as_slice()) {
                Ok(song) => {
                    let index = (position.max(0) as usize).min(songs.len());
                    songs.insert(index, song);
                }
                Err(err) => tracing::warn!("Dropping undecodable unresolved entry: {:?}", err),
            }
        }

        Ok(Some(PlaylistSnapshot {
            playlist: portable_playlist(playlist),
            keys: songs.iter().map(song_key).collect(),
            songs: songs
                .into_iter()
                .map(|song| portable_song(song).encode_to_vec())
                .collect(),
        }))
    }

    /// Current content of an entity, ready to send.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn export(&self, key: &EntityKey) -> Result<Option<SyncItem>, LanSyncError> {
        let Some(entry) = self.db.sync.get_entry(key.kind.as_db(), &key.id).await? else {
            return Ok(None);
        };
        let deleted_item = SyncItem {
            key: key.clone(),
            updated_at: entry.updated_at,
            deleted: true,
            payload: None,
        };
        if entry.deleted {
            return Ok(Some(deleted_item));
        }
        let payload = match key.kind {
            EntityKind::Playlist => self.export_playlist(&key.id).await?,
            EntityKind::History => self.export_history(&key.id).await?,
            EntityKind::Preference => self.export_preference(&key.id),
        };
        Ok(match payload {
            Some(payload) => Some(SyncItem {
                key: key.clone(),
                updated_at: entry.updated_at,
                deleted: false,
                payload: Some(payload),
            }),
            None if key.kind == EntityKind::History => None,
            None => Some(deleted_item),
        })
    }

    #[tracing::instrument(level = "trace", skip_all)]
    async fn export_playlist(&self, playlist_id: &str) -> Result<Option<Payload>, LanSyncError> {
        let Some(snapshot) = self.playlist_snapshot(playlist_id).await? else {
            return Ok(None);
        };
        Ok(Some(Payload::Playlist(PlaylistPayload {
            playlist: snapshot.playlist.encode_to_vec(),
            entries: snapshot
                .songs
                .into_iter()
                .enumerate()
                .map(|(position, song)| PlaylistEntry {
                    position: position as i64,
                    song,
                })
                .collect(),
        })))
    }

    #[tracing::instrument(level = "trace", skip_all)]
    async fn export_history(&self, sync_uid: &str) -> Result<Option<Payload>, LanSyncError> {
        Ok(self.db.sync.get_history(sync_uid).await?.map(|row| {
            Payload::History(HistoryPayload {
                song_id: row.song_id,
                started_at: row.started_at,
                listened_seconds: row.listened_seconds,
                song_duration: row.song_duration,
                completed: row.completed,
                skipped: row.skipped,
                replayed: row.replayed,
                playback_origin: Some(playback_source_to_str(row.source).to_string()),
                song_data: row.song_data,
            })
        }))
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn export_preference(&self, key: &str) -> Option<Payload> {
        if !is_syncable_preference(key) {
            return None;
        }
        self.prefs.read_for_sync(key).map(|value| {
            Payload::Preference(PreferencePayload {
                secure: value.secure,
                value: value.bytes,
            })
        })
    }

    // Incoming -------------------------------------------------------------

    /// Applies a version received from `peer_id`, replacing the local one.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn apply(&self, item: SyncItem, peer_id: &str) -> Result<(), LanSyncError> {
        match item.key.kind {
            EntityKind::Playlist => self.apply_playlist(item, peer_id, false).await,
            EntityKind::History => self.apply_history(item, peer_id).await,
            EntityKind::Preference => self.apply_preference(item, peer_id).await,
        }
    }

    /// Merges a remote playlist into the local one (songs from both, local
    /// order first). The merged result is then sent back to the peer.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn apply_union(&self, item: SyncItem, peer_id: &str) -> Result<(), LanSyncError> {
        if item.key.kind != EntityKind::Playlist || item.deleted {
            return self.apply(item, peer_id).await;
        }
        self.apply_playlist(item, peer_id, true).await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn apply_playlist(
        &self,
        item: SyncItem,
        peer_id: &str,
        merge_with_local: bool,
    ) -> Result<(), LanSyncError> {
        let playlist_id = item.key.id.clone();
        let payload = match item.payload {
            Some(Payload::Playlist(payload)) if !item.deleted => payload,
            _ => {
                self.db.sync.delete_playlist(&playlist_id).await?;
                self.db
                    .sync
                    .record_applied(
                        EntityKind::Playlist.as_db(),
                        &playlist_id,
                        item.updated_at,
                        true,
                        peer_id,
                    )
                    .await?;
                return Ok(());
            }
        };

        let mut playlist = Playlist::decode(payload.playlist.as_slice())
            .map_err(|err| LanSyncError::Protocol(format!("Bad playlist payload: {err}")))?;
        playlist.playlist_id = Some(playlist_id.clone());

        let (entries, updated_at) = if merge_with_local {
            (
                self.union_entries(&playlist_id, payload.entries).await?,
                now_ms(),
            )
        } else {
            (payload.entries, item.updated_at)
        };

        let resolved = self.resolve_entries(entries).await?;
        self.db
            .sync
            .replace_playlist(&playlist, &resolved.songs, &resolved.unresolved)
            .await?;
        self.db
            .sync
            .record_applied(
                EntityKind::Playlist.as_db(),
                &playlist_id,
                updated_at,
                false,
                peer_id,
            )
            .await?;
        if let Some(stored) = self.db.sync.get_playlist(&playlist_id).await? {
            self.db.on_playlist_updated.emit(stored);
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn union_entries(
        &self,
        playlist_id: &str,
        remote: Vec<PlaylistEntry>,
    ) -> Result<Vec<PlaylistEntry>, LanSyncError> {
        let Some(local) = self.playlist_snapshot(playlist_id).await? else {
            return Ok(remote);
        };
        let mut seen: HashSet<String> = local.keys.iter().cloned().collect();
        let mut merged: Vec<Vec<u8>> = local.songs;
        for entry in remote {
            let key = Song::decode(entry.song.as_slice())
                .map(|song| song_key(&song))
                .unwrap_or_default();
            if seen.insert(key) {
                merged.push(entry.song);
            }
        }
        Ok(merged
            .into_iter()
            .enumerate()
            .map(|(position, song)| PlaylistEntry {
                position: position as i64,
                song,
            })
            .collect())
    }

    /// Maps songs from another device onto this library. Streaming songs are
    /// added to the library if missing; local files are matched to this
    /// device's copy, or kept aside as unresolved when the file is not here.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve_entries(
        &self,
        entries: Vec<PlaylistEntry>,
    ) -> Result<ResolvedEntries, LanSyncError> {
        let mut resolved = ResolvedEntries {
            songs: Vec::new(),
            unresolved: Vec::new(),
        };
        let mut to_insert: Vec<(i64, Vec<u8>, Song)> = Vec::new();

        for entry in entries {
            match self.classify_entry(entry).await? {
                EntryResolution::Resolved(position, id) => resolved.songs.push((position, id)),
                EntryResolution::Unresolved(position, bytes) => {
                    resolved.unresolved.push((position, bytes))
                }
                EntryResolution::Insert(position, bytes, song) => {
                    to_insert.push((position, bytes, *song))
                }
                EntryResolution::Skip => {}
            }
        }

        self.insert_remote_songs(to_insert, &mut resolved).await;
        Ok(resolved)
    }

    #[tracing::instrument(level = "trace", skip_all)]
    async fn classify_entry(&self, entry: PlaylistEntry) -> Result<EntryResolution, LanSyncError> {
        let song = match Song::decode(entry.song.as_slice()) {
            Ok(song) => song,
            Err(err) => {
                tracing::warn!("Skipping undecodable playlist entry: {:?}", err);
                return Ok(EntryResolution::Skip);
            }
        };
        let Some(inner) = song.song.as_ref() else {
            return Ok(EntryResolution::Skip);
        };
        if is_local_song(inner) {
            return Ok(
                match self.db.sync.find_local_song(&local_query(inner)).await? {
                    Some(id) => EntryResolution::Resolved(entry.position, id),
                    None => EntryResolution::Unresolved(entry.position, entry.song),
                },
            );
        }
        if let Some(id) = inner.id.clone()
            && self.db.sync.song_exists(&id).await?
        {
            return Ok(EntryResolution::Resolved(entry.position, id));
        }
        Ok(EntryResolution::Insert(
            entry.position,
            entry.song,
            Box::new(song),
        ))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn insert_remote_songs(
        &self,
        to_insert: Vec<(i64, Vec<u8>, Song)>,
        resolved: &mut ResolvedEntries,
    ) {
        if to_insert.is_empty() {
            return;
        }
        let mut songs: Vec<Song> = to_insert.iter().map(|(_, _, song)| song.clone()).collect();
        match self.db.ensure_songs_exist_hidden(&mut songs).await {
            Ok(()) => {
                for ((position, bytes, _), song) in to_insert.into_iter().zip(songs.iter()) {
                    match song.song.as_ref().and_then(|inner| inner.id.clone()) {
                        Some(id) => resolved.songs.push((position, id)),
                        None => resolved.unresolved.push((position, bytes)),
                    }
                }
            }
            Err(err) => {
                tracing::error!("Failed to add synced songs to library: {:?}", err);
                resolved.unresolved.extend(
                    to_insert
                        .into_iter()
                        .map(|(position, bytes, _)| (position, bytes)),
                );
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn apply_history(&self, item: SyncItem, peer_id: &str) -> Result<(), LanSyncError> {
        let Some(Payload::History(payload)) = item.payload else {
            return Ok(());
        };
        let row = HistoryRow {
            sync_uid: item.key.id.clone(),
            song_id: payload.song_id,
            started_at: payload.started_at,
            listened_seconds: payload.listened_seconds,
            song_duration: payload.song_duration,
            completed: payload.completed,
            skipped: payload.skipped,
            replayed: payload.replayed,
            source: source_from_peer(payload.playback_origin.as_deref()),
            song_data: payload.song_data,
        };
        if self.db.sync.apply_history(&row).await? {
            self.db
                .sync
                .record_applied(
                    EntityKind::History.as_db(),
                    &item.key.id,
                    row.started_at,
                    false,
                    peer_id,
                )
                .await?;
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn apply_preference(&self, item: SyncItem, peer_id: &str) -> Result<(), LanSyncError> {
        let key = item.key.id.clone();
        if !is_syncable_preference(&key) {
            tracing::warn!("Ignoring device-specific preference from peer");
            return Ok(());
        }
        let value = match item.payload {
            Some(Payload::Preference(payload)) if !item.deleted => Some(SyncPreferenceValue {
                secure: payload.secure,
                bytes: payload.value,
            }),
            _ => None,
        };
        let is_missing = value.is_none() && self.prefs.get(&key).is_none();

        self.suppressed.lock().unwrap().insert(key.clone());
        let written = if is_missing {
            Ok(())
        } else {
            self.prefs.write_from_sync(&key, value)
        };
        self.suppressed.lock().unwrap().remove(&key);
        written?;

        self.db
            .sync
            .record_applied(
                EntityKind::Preference.as_db(),
                &key,
                item.updated_at,
                item.deleted,
                peer_id,
            )
            .await?;
        Ok(())
    }

    /// Maps a song from another device's queue onto this library. Local files
    /// that do not exist here return None.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn resolve_queue_song(&self, song: Song) -> Result<Option<Song>, LanSyncError> {
        let Some(inner) = song.song.as_ref() else {
            return Ok(None);
        };
        if !is_local_song(inner) {
            return Ok(Some(song));
        }
        let Some(id) = self.db.sync.find_local_song(&local_query(inner)).await? else {
            return Ok(None);
        };
        let found = self
            .db
            .get_songs_by_options(GetSongOptions {
                song: Some(SearchableSong {
                    id: Some(id),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .await?;
        Ok(found.into_iter().next())
    }
}
