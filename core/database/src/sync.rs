use prost::Message;
use songs_proto::moosync::types::{PlaybackSource, Playlist, SmartPlaylistConfig};
use sqlx::Row;
use tracing::{debug, info};
use types::recommendations::{
    playback_source_from_str, playback_source_to_str, song_primary_artist_norm,
};

use crate::{
    analytics_query::{decode_song, extract_song_extension},
    error::DatabaseError,
    pool::DbPools,
};

pub const KIND_PLAYLIST: &str = "playlist";
pub const KIND_HISTORY: &str = "history";
pub const KIND_PREFERENCE: &str = "pref";

const NOW_MS_SQL: &str = "CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncLogEntry {
    pub kind: String,
    pub entity_id: String,
    pub updated_at: i64,
    pub seq: i64,
    pub deleted: bool,
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncPeerRow {
    pub peer_id: String,
    pub peer_name: String,
    pub last_address: Option<String>,
    pub last_port: Option<i64>,
    pub sent_seq: i64,
    pub paired_at: i64,
    pub last_sync_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HistoryRow {
    pub sync_uid: String,
    pub song_id: String,
    pub started_at: i64,
    pub listened_seconds: f64,
    pub song_duration: Option<f64>,
    pub completed: bool,
    pub skipped: bool,
    pub replayed: bool,
    pub source: PlaybackSource,
    pub song_data: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LocalSongQuery {
    pub id: Option<String>,
    pub hash: Option<String>,
    pub title: Option<String>,
    pub duration_ms: Option<i64>,
}

#[tracing::instrument(level = "trace", skip_all)]
fn entry_from_row(row: &sqlx::sqlite::SqliteRow) -> SyncLogEntry {
    let deleted: i64 = row.get("deleted");
    SyncLogEntry {
        kind: row.get("kind"),
        entity_id: row.get("entity_id"),
        updated_at: row.get("updated_at"),
        seq: row.get("seq"),
        deleted: deleted != 0,
        source: row.get("source"),
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn peer_from_row(row: &sqlx::sqlite::SqliteRow) -> SyncPeerRow {
    SyncPeerRow {
        peer_id: row.get("peer_id"),
        peer_name: row.get("peer_name"),
        last_address: row.get("last_address"),
        last_port: row.get("last_port"),
        sent_seq: row.get("sent_seq"),
        paired_at: row.get("paired_at"),
        last_sync_at: row.get("last_sync_at"),
    }
}

#[derive(Clone)]
pub struct SyncRepository {
    pools: DbPools,
}

impl SyncRepository {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(pools: DbPools) -> Self { Self { pools } }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn max_seq(&self) -> Result<i64, DatabaseError> {
        let value: Option<i64> = sqlx::query_scalar("SELECT MAX(seq) FROM sync_log")
            .fetch_one(&self.pools.read)
            .await
            .map_err(DatabaseError::Query)?;
        Ok(value.unwrap_or(0))
    }

    /// Changes this device has that `peer_id` has not received yet: newer than
    /// the peer's watermark and not originally received from that same peer.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn pending_for_peer(
        &self,
        peer_id: &str,
        sent_seq: i64,
    ) -> Result<Vec<SyncLogEntry>, DatabaseError> {
        let rows = sqlx::query(
            "SELECT kind, entity_id, updated_at, seq, deleted, source FROM sync_log
             WHERE seq > ?1 AND (source IS NULL OR source != ?2)
             ORDER BY seq ASC",
        )
        .bind(sent_seq)
        .bind(peer_id)
        .fetch_all(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)?;
        debug!("Found {} pending sync entries", rows.len());
        Ok(rows.iter().map(entry_from_row).collect())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn count_pending_for_peer(
        &self,
        peer_id: &str,
        sent_seq: i64,
    ) -> Result<i64, DatabaseError> {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM sync_log WHERE seq > ?1 AND (source IS NULL OR source != ?2)",
        )
        .bind(sent_seq)
        .bind(peer_id)
        .fetch_one(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_entry(
        &self,
        kind: &str,
        entity_id: &str,
    ) -> Result<Option<SyncLogEntry>, DatabaseError> {
        let row = sqlx::query(
            "SELECT kind, entity_id, updated_at, seq, deleted, source FROM sync_log
             WHERE kind = ?1 AND entity_id = ?2",
        )
        .bind(kind)
        .bind(entity_id)
        .fetch_optional(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)?;
        Ok(row.as_ref().map(entry_from_row))
    }

    /// Records a change made on this device for entities that are not tracked
    /// by SQL triggers (preferences).
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn record_local_change(
        &self,
        kind: &str,
        entity_id: &str,
        deleted: bool,
    ) -> Result<(), DatabaseError> {
        let query = format!(
            "INSERT INTO sync_log (kind, entity_id, updated_at, seq, deleted, source)
             VALUES (?1, ?2, {NOW_MS_SQL}, (SELECT COALESCE(MAX(seq), 0) + 1 FROM sync_log), ?3, NULL)
             ON CONFLICT(kind, entity_id) DO UPDATE SET
                 updated_at = excluded.updated_at, seq = excluded.seq,
                 deleted = excluded.deleted, source = NULL"
        );
        sqlx::query(&query)
            .bind(kind)
            .bind(entity_id)
            .bind(i64::from(deleted))
            .execute(&self.pools.write)
            .await
            .map_err(DatabaseError::Query)?;
        Ok(())
    }

    /// Records an entity that existed before change tracking started, with an
    /// unknown age (0) so any real change on another device wins over it.
    /// Does nothing if the entity is already tracked.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn record_backfill(&self, kind: &str, entity_id: &str) -> Result<(), DatabaseError> {
        sqlx::query(
            "INSERT INTO sync_log (kind, entity_id, updated_at, seq, deleted, source)
             VALUES (?1, ?2, 0, (SELECT COALESCE(MAX(seq), 0) + 1 FROM sync_log), 0, NULL)
             ON CONFLICT(kind, entity_id) DO NOTHING",
        )
        .bind(kind)
        .bind(entity_id)
        .execute(&self.pools.write)
        .await
        .map_err(DatabaseError::Query)?;
        Ok(())
    }

    /// Stamps an entity with the metadata of the remote version that was just
    /// applied, so it keeps the remote timestamp and is not echoed back.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn record_applied(
        &self,
        kind: &str,
        entity_id: &str,
        updated_at: i64,
        deleted: bool,
        source: &str,
    ) -> Result<(), DatabaseError> {
        sqlx::query(
            "INSERT INTO sync_log (kind, entity_id, updated_at, seq, deleted, source)
             VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(seq), 0) + 1 FROM sync_log), ?4, ?5)
             ON CONFLICT(kind, entity_id) DO UPDATE SET
                 updated_at = excluded.updated_at, seq = excluded.seq,
                 deleted = excluded.deleted, source = excluded.source",
        )
        .bind(kind)
        .bind(entity_id)
        .bind(updated_at)
        .bind(i64::from(deleted))
        .bind(source)
        .execute(&self.pools.write)
        .await
        .map_err(DatabaseError::Query)?;
        Ok(())
    }

    // Peers ----------------------------------------------------------------

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn list_peers(&self) -> Result<Vec<SyncPeerRow>, DatabaseError> {
        let rows = sqlx::query(
            "SELECT peer_id, peer_name, last_address, last_port, sent_seq, paired_at, last_sync_at
             FROM sync_peers ORDER BY peer_name",
        )
        .fetch_all(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)?;
        Ok(rows.iter().map(peer_from_row).collect())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_peer(&self, peer_id: &str) -> Result<Option<SyncPeerRow>, DatabaseError> {
        let row = sqlx::query(
            "SELECT peer_id, peer_name, last_address, last_port, sent_seq, paired_at, last_sync_at
             FROM sync_peers WHERE peer_id = ?1",
        )
        .bind(peer_id)
        .fetch_optional(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)?;
        Ok(row.as_ref().map(peer_from_row))
    }

    /// Adds a newly paired peer. Re-pairing an existing peer keeps nothing of
    /// the previous watermark, so the next sync re-sends everything (the
    /// receiving side ignores what it already has).
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn upsert_peer(
        &self,
        peer_id: &str,
        peer_name: &str,
        address: Option<&str>,
        port: Option<i64>,
        paired_at: i64,
    ) -> Result<(), DatabaseError> {
        sqlx::query(
            "INSERT INTO sync_peers (peer_id, peer_name, last_address, last_port, sent_seq, paired_at)
             VALUES (?1, ?2, ?3, ?4, 0, ?5)
             ON CONFLICT(peer_id) DO UPDATE SET
                 peer_name = excluded.peer_name,
                 last_address = COALESCE(excluded.last_address, last_address),
                 last_port = COALESCE(excluded.last_port, last_port),
                 sent_seq = 0,
                 paired_at = excluded.paired_at",
        )
        .bind(peer_id)
        .bind(peer_name)
        .bind(address)
        .bind(port)
        .bind(paired_at)
        .execute(&self.pools.write)
        .await
        .map_err(DatabaseError::Query)?;
        info!("Stored paired sync peer");
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn update_peer_address(
        &self,
        peer_id: &str,
        address: &str,
        port: i64,
    ) -> Result<(), DatabaseError> {
        sqlx::query("UPDATE sync_peers SET last_address = ?1, last_port = ?2 WHERE peer_id = ?3")
            .bind(address)
            .bind(port)
            .bind(peer_id)
            .execute(&self.pools.write)
            .await
            .map_err(DatabaseError::Query)?;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn update_peer_name(&self, peer_id: &str, name: &str) -> Result<(), DatabaseError> {
        sqlx::query("UPDATE sync_peers SET peer_name = ?1 WHERE peer_id = ?2")
            .bind(name)
            .bind(peer_id)
            .execute(&self.pools.write)
            .await
            .map_err(DatabaseError::Query)?;
        Ok(())
    }

    /// Advances the watermark after a completed sync. Never moves backwards.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn mark_synced(
        &self,
        peer_id: &str,
        sent_seq: i64,
        synced_at: i64,
    ) -> Result<(), DatabaseError> {
        sqlx::query(
            "UPDATE sync_peers SET sent_seq = MAX(sent_seq, ?1), last_sync_at = ?2
             WHERE peer_id = ?3",
        )
        .bind(sent_seq)
        .bind(synced_at)
        .bind(peer_id)
        .execute(&self.pools.write)
        .await
        .map_err(DatabaseError::Query)?;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn remove_peer(&self, peer_id: &str) -> Result<(), DatabaseError> {
        sqlx::query("DELETE FROM sync_peers WHERE peer_id = ?1")
            .bind(peer_id)
            .execute(&self.pools.write)
            .await
            .map_err(DatabaseError::Query)?;
        info!("Removed sync peer");
        Ok(())
    }

    // Playlists ------------------------------------------------------------

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_playlist(&self, playlist_id: &str) -> Result<Option<Playlist>, DatabaseError> {
        let row = sqlx::query(
            "SELECT playlist_id, playlist_name, playlist_coverpath, playlist_song_count,
                    playlist_desc, playlist_path, extension, icon, library_item,
                    smart_playlist_config
             FROM playlists WHERE playlist_id = ?1",
        )
        .bind(playlist_id)
        .fetch_optional(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)?;
        Ok(row.map(|row| {
            let library_item: i64 = row.get("library_item");
            let song_count: i64 = row.get("playlist_song_count");
            let smart_bytes: Option<Vec<u8>> = row.get("smart_playlist_config");
            Playlist {
                playlist_id: row.get("playlist_id"),
                playlist_name: row.get("playlist_name"),
                playlist_coverpath: row.get("playlist_coverpath"),
                playlist_song_count: song_count as f64,
                playlist_desc: row.get("playlist_desc"),
                playlist_path: row.get("playlist_path"),
                extension: row.get("extension"),
                icon: row.get("icon"),
                library_item: Some(library_item != 0),
                smart_playlist_config: smart_bytes
                    .and_then(|bytes| SmartPlaylistConfig::decode(bytes.as_slice()).ok()),
            }
        }))
    }

    /// Song ids of a playlist in display order.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn playlist_song_ids(&self, playlist_id: &str) -> Result<Vec<String>, DatabaseError> {
        sqlx::query_scalar(
            "SELECT song FROM playlist_bridge WHERE playlist = ?1 ORDER BY position ASC, song ASC",
        )
        .bind(playlist_id)
        .fetch_all(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn unresolved_entries(
        &self,
        playlist_id: &str,
    ) -> Result<Vec<(i64, Vec<u8>)>, DatabaseError> {
        let rows = sqlx::query(
            "SELECT position, song_data FROM sync_unresolved WHERE playlist_id = ?1
             ORDER BY position ASC",
        )
        .bind(playlist_id)
        .fetch_all(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)?;
        Ok(rows
            .iter()
            .map(|row| (row.get("position"), row.get("song_data")))
            .collect())
    }

    /// Writes the playlist row and replaces its full song list (resolved ids
    /// with their positions, plus unresolved entries) in one transaction.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn replace_playlist(
        &self,
        playlist: &Playlist,
        songs: &[(i64, String)],
        unresolved: &[(i64, Vec<u8>)],
    ) -> Result<(), DatabaseError> {
        let Some(playlist_id) = playlist.playlist_id.as_deref() else {
            return Err(DatabaseError::PlaylistNotFound);
        };
        let mut tx = self
            .pools
            .write
            .begin()
            .await
            .map_err(DatabaseError::Transaction)?;

        let smart_config = playlist
            .smart_playlist_config
            .as_ref()
            .map(Message::encode_to_vec);
        sqlx::query(
            "INSERT INTO playlists (
                playlist_id, playlist_name, playlist_coverpath, playlist_song_count,
                playlist_desc, playlist_path, extension, icon, library_item,
                smart_playlist_config
             ) VALUES (?1, ?2, ?3, 0, ?4, NULL, ?5, ?6, COALESCE(?7, 1), ?8)
             ON CONFLICT(playlist_id) DO UPDATE SET
                playlist_name = excluded.playlist_name,
                playlist_coverpath = excluded.playlist_coverpath,
                playlist_desc = excluded.playlist_desc,
                extension = excluded.extension,
                icon = excluded.icon,
                library_item = excluded.library_item,
                smart_playlist_config = excluded.smart_playlist_config",
        )
        .bind(playlist_id)
        .bind(&playlist.playlist_name)
        .bind(&playlist.playlist_coverpath)
        .bind(&playlist.playlist_desc)
        .bind(&playlist.extension)
        .bind(&playlist.icon)
        .bind(playlist.library_item)
        .bind(smart_config)
        .execute(&mut *tx)
        .await
        .map_err(DatabaseError::Query)?;

        sqlx::query("DELETE FROM playlist_bridge WHERE playlist = ?1")
            .bind(playlist_id)
            .execute(&mut *tx)
            .await
            .map_err(DatabaseError::Query)?;

        for (position, song_id) in songs {
            sqlx::query(
                "INSERT OR IGNORE INTO playlist_bridge (playlist, song, position) VALUES (?1, ?2, ?3)",
            )
            .bind(playlist_id)
            .bind(song_id)
            .bind(position)
            .execute(&mut *tx)
            .await
            .map_err(DatabaseError::Query)?;
        }

        sqlx::query("DELETE FROM sync_unresolved WHERE playlist_id = ?1")
            .bind(playlist_id)
            .execute(&mut *tx)
            .await
            .map_err(DatabaseError::Query)?;

        for (position, song_data) in unresolved {
            sqlx::query(
                "INSERT OR REPLACE INTO sync_unresolved (playlist_id, position, song_data)
                 VALUES (?1, ?2, ?3)",
            )
            .bind(playlist_id)
            .bind(position)
            .bind(song_data)
            .execute(&mut *tx)
            .await
            .map_err(DatabaseError::Query)?;
        }

        tx.commit().await.map_err(DatabaseError::Transaction)?;
        info!("Replaced playlist from sync");
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn delete_playlist(&self, playlist_id: &str) -> Result<(), DatabaseError> {
        sqlx::query("DELETE FROM playlists WHERE playlist_id = ?1")
            .bind(playlist_id)
            .execute(&self.pools.write)
            .await
            .map_err(DatabaseError::Query)?;
        Ok(())
    }

    /// Finds the library id of a local file song that matches a song coming
    /// from another device: same id, then same file hash, then same title and
    /// duration (within 2 seconds).
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn find_local_song(
        &self,
        query: &LocalSongQuery,
    ) -> Result<Option<String>, DatabaseError> {
        sqlx::query_scalar(
            "SELECT _id FROM allsongs
             WHERE (?1 IS NOT NULL AND _id = ?1)
                OR (?2 IS NOT NULL AND hash = ?2)
                OR (?3 IS NOT NULL AND lower(title) = lower(?3)
                    AND ?4 IS NOT NULL AND ABS(COALESCE(duration, 0) - ?4) <= 2000)
             ORDER BY CASE
                WHEN _id = ?1 THEN 0
                WHEN hash = ?2 THEN 1
                ELSE 2 END
             LIMIT 1",
        )
        .bind(&query.id)
        .bind(&query.hash)
        .bind(&query.title)
        .bind(query.duration_ms)
        .fetch_optional(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn song_exists(&self, song_id: &str) -> Result<bool, DatabaseError> {
        let found: Option<i64> = sqlx::query_scalar("SELECT 1 FROM allsongs WHERE _id = ?1")
            .bind(song_id)
            .fetch_optional(&self.pools.read)
            .await
            .map_err(DatabaseError::Query)?;
        Ok(found.is_some())
    }

    // Listening history ----------------------------------------------------

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_history(&self, sync_uid: &str) -> Result<Option<HistoryRow>, DatabaseError> {
        let row = sqlx::query(
            "SELECT h.sync_uid, h.song_id, h.started_at, h.listened_seconds, h.song_duration,
                    h.completed, h.skipped, h.replayed, h.source, s.song_data
             FROM listening_history h
             LEFT JOIN analytics_songs s ON s.song_id = h.song_id
             WHERE h.sync_uid = ?1",
        )
        .bind(sync_uid)
        .fetch_optional(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)?;
        Ok(row.map(|row| {
            let completed: i64 = row.get("completed");
            let skipped: i64 = row.get("skipped");
            let replayed: i64 = row.get("replayed");
            HistoryRow {
                sync_uid: row.get("sync_uid"),
                song_id: row.get("song_id"),
                started_at: row.get("started_at"),
                listened_seconds: row.get("listened_seconds"),
                song_duration: row.get("song_duration"),
                completed: completed != 0,
                skipped: skipped != 0,
                replayed: replayed != 0,
                source: playback_source_from_str(row.get("source")),
                song_data: row.get("song_data"),
            }
        }))
    }

    /// Inserts a playback session recorded on another device and folds it
    /// into the aggregated analytics exactly like a local session would be.
    /// Returns false when the session was already known (idempotent).
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn apply_history(&self, event: &HistoryRow) -> Result<bool, DatabaseError> {
        let mut tx = self
            .pools
            .write
            .begin()
            .await
            .map_err(DatabaseError::Transaction)?;

        let exists: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM listening_history WHERE sync_uid = ?1")
                .bind(&event.sync_uid)
                .fetch_optional(&mut *tx)
                .await
                .map_err(DatabaseError::Query)?;
        if exists.is_some() {
            tx.rollback().await.map_err(DatabaseError::Transaction)?;
            return Ok(false);
        }

        if let Some(song_data) = &event.song_data {
            let song = decode_song(Some(song_data));
            sqlx::query(
                "INSERT INTO analytics_songs (song_id, song_data, updated_at, extension, primary_artist_norm)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(song_id) DO UPDATE SET
                     song_data = excluded.song_data,
                     updated_at = excluded.updated_at,
                     extension = excluded.extension,
                     primary_artist_norm = excluded.primary_artist_norm
                 WHERE excluded.updated_at >= analytics_songs.updated_at",
            )
            .bind(&event.song_id)
            .bind(song_data)
            .bind(event.started_at)
            .bind(song.as_ref().and_then(extract_song_extension))
            .bind(song.as_ref().map(song_primary_artist_norm))
            .execute(&mut *tx)
            .await
            .map_err(DatabaseError::Query)?;
        }

        let played = event.listened_seconds >= 5.0 || event.completed;
        let last_played_at = played.then_some(event.started_at);
        let last_skipped_at = event.skipped.then_some(event.started_at);

        sqlx::query(
            "INSERT INTO analytics (song_id, play_count, play_time, skip_count, complete_count, replay_count, last_played_at, last_skipped_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(song_id) DO UPDATE SET
                 play_count = play_count + excluded.play_count,
                 play_time = play_time + excluded.play_time,
                 skip_count = skip_count + excluded.skip_count,
                 complete_count = complete_count + excluded.complete_count,
                 replay_count = replay_count + excluded.replay_count,
                 last_played_at = COALESCE(MAX(last_played_at, excluded.last_played_at), last_played_at, excluded.last_played_at),
                 last_skipped_at = COALESCE(MAX(last_skipped_at, excluded.last_skipped_at), last_skipped_at, excluded.last_skipped_at)",
        )
        .bind(&event.song_id)
        .bind(i64::from(played))
        .bind(event.listened_seconds)
        .bind(i64::from(event.skipped))
        .bind(i64::from(event.completed))
        .bind(i64::from(event.replayed))
        .bind(last_played_at)
        .bind(last_skipped_at)
        .execute(&mut *tx)
        .await
        .map_err(DatabaseError::Query)?;

        sqlx::query(
            "INSERT INTO listening_history (song_id, started_at, listened_seconds, song_duration, completed, skipped, replayed, source, sync_uid)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )
        .bind(&event.song_id)
        .bind(event.started_at)
        .bind(event.listened_seconds)
        .bind(event.song_duration)
        .bind(i64::from(event.completed))
        .bind(i64::from(event.skipped))
        .bind(i64::from(event.replayed))
        .bind(playback_source_to_str(event.source))
        .bind(&event.sync_uid)
        .execute(&mut *tx)
        .await
        .map_err(DatabaseError::Query)?;

        tx.commit().await.map_err(DatabaseError::Transaction)?;
        Ok(true)
    }

    /// Rough payload size of pending changes, used to decide whether to show
    /// the blocking "syncing" popup.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn estimate_size(&self, entries: &[SyncLogEntry]) -> Result<u64, DatabaseError> {
        let mut total: u64 = 0;
        for entry in entries {
            total += self.estimate_entry_size(entry).await?;
        }
        Ok(total)
    }

    #[tracing::instrument(level = "trace", skip_all)]
    async fn estimate_entry_size(&self, entry: &SyncLogEntry) -> Result<u64, DatabaseError> {
        const SONG_ESTIMATE: u64 = 700;
        if entry.deleted {
            return Ok(64);
        }
        if entry.kind == KIND_PLAYLIST {
            let count: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM playlist_bridge WHERE playlist = ?1")
                    .bind(&entry.entity_id)
                    .fetch_one(&self.pools.read)
                    .await
                    .map_err(DatabaseError::Query)?;
            return Ok(256 + count.max(0) as u64 * SONG_ESTIMATE);
        }
        if entry.kind == KIND_HISTORY {
            return Ok(SONG_ESTIMATE);
        }
        Ok(256)
    }
}
