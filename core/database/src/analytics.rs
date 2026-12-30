use std::collections::HashSet;

use prost::Message;
use songs_proto::moosync::types::{
    AnalyticsQueryOptions, ArtistAnalytics, GenreAnalytics, ListeningHistoryEntry, PlaybackSource,
    Song, SongAnalytics,
};
use sqlx::{QueryBuilder, Row, Sqlite, Transaction};
use tracing::warn;
use types::recommendations::{
    playback_source_from_str, playback_source_to_str, song_primary_artist_norm,
    song_title_artist_key,
};

use crate::{
    analytics_aggregation::{
        FilteredSongMetricRow, aggregate_top_artists, aggregate_top_genres,
        is_rediscover_song_playable,
    },
    analytics_query::{
        AffinityColumns, compute_next_page_token, current_unix_timestamp, decode_song,
        extract_song_extension, extract_song_id, parse_pagination, push_affinity_expr,
        push_listening_history_filters, push_rediscover_active_extensions_filter,
        push_song_metrics_subquery, song_metrics_order_by,
    },
    error::DatabaseError,
    models::LibraryCounts,
    pool::DbPools,
};

/// Input payload for recording a finalized playback session.
#[derive(Debug, Clone)]
pub struct PlaybackSessionRecord<'a> {
    pub song: &'a Song,
    pub started_at: i64,
    pub listened_seconds: f64,
    pub completed: bool,
    pub skipped: bool,
    pub source: PlaybackSource,
    pub session_id: Option<i64>,
    pub replayed: bool,
}

/// Paginated song analytics rows along with total listen time and row count.
#[derive(Debug, Clone)]
pub struct PagedSongAnalytics {
    pub total_listen_time: f64,
    pub songs: Vec<SongAnalytics>,
    pub next_page_token: Option<String>,
    pub total_count: u64,
}

/// Paginated artist analytics rows merged across providers.
#[derive(Debug, Clone)]
pub struct PagedArtistAnalytics {
    pub artists: Vec<ArtistAnalytics>,
    pub next_page_token: Option<String>,
    pub total_count: u64,
}

/// Paginated genre analytics rows merged across providers.
#[derive(Debug, Clone)]
pub struct PagedGenreAnalytics {
    pub genres: Vec<GenreAnalytics>,
    pub next_page_token: Option<String>,
    pub total_count: u64,
}

/// Paginated listening history entries ordered most-recent first.
#[derive(Debug, Clone)]
pub struct PagedListeningHistory {
    pub entries: Vec<ListeningHistoryEntry>,
    pub next_page_token: Option<String>,
    pub total_count: u64,
}

/// Upserts a song snapshot and its indexed extension/artist columns into
/// `analytics_songs`.
#[tracing::instrument(level = "debug", skip_all)]
async fn upsert_analytics_song(
    transaction: &mut Transaction<'_, Sqlite>,
    song_id: &str,
    song: &Song,
    updated_at: i64,
) -> Result<(), DatabaseError> {
    let song_bytes = song.encode_to_vec();
    let extension = extract_song_extension(song);
    let primary_artist_norm = song_primary_artist_norm(song);

    sqlx::query(
        "INSERT INTO analytics_songs (song_id, song_data, updated_at, extension, primary_artist_norm)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(song_id) DO UPDATE SET
             song_data = excluded.song_data,
             updated_at = excluded.updated_at,
             extension = excluded.extension,
             primary_artist_norm = excluded.primary_artist_norm",
    )
    .bind(song_id)
    .bind(song_bytes)
    .bind(updated_at)
    .bind(extension)
    .bind(primary_artist_norm)
    .execute(&mut **transaction)
    .await
    .map_err(DatabaseError::Query)?;
    Ok(())
}

/// Repository for recording and querying listening analytics and
/// recommendations data.
#[derive(Clone)]
pub struct AnalyticsRepository {
    pools: DbPools,
}

impl AnalyticsRepository {
    /// Creates a new `AnalyticsRepository` backed by the given SQLite pools.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(pools: DbPools) -> Self { Self { pools } }

    /// Backfills `extension` and `primary_artist_norm` for legacy
    /// `analytics_songs` rows.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn backfill_analytics_songs(&self) -> Result<u64, DatabaseError> {
        let rows = sqlx::query(
            "SELECT song_id, song_data FROM analytics_songs WHERE primary_artist_norm IS NULL",
        )
        .fetch_all(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)?;

        if rows.is_empty() {
            return Ok(0);
        }

        let mut transaction = self
            .pools
            .write
            .begin()
            .await
            .map_err(DatabaseError::Query)?;

        let mut updated = 0u64;
        for row in rows {
            let song_id: String = row.get("song_id");
            let song_data: Vec<u8> = row.get("song_data");
            let decoded = decode_song(Some(&song_data));
            let extension = decoded
                .as_ref()
                .and_then(extract_song_extension)
                .map(ToString::to_string);
            let primary_artist_norm = decoded
                .as_ref()
                .map(song_primary_artist_norm)
                .unwrap_or_default();

            sqlx::query(
                "UPDATE analytics_songs SET extension = ?1, primary_artist_norm = ?2 WHERE song_id = ?3",
            )
            .bind(extension)
            .bind(primary_artist_norm)
            .bind(song_id)
            .execute(&mut *transaction)
            .await
            .map_err(DatabaseError::Query)?;
            updated += 1;
        }

        transaction.commit().await.map_err(DatabaseError::Query)?;
        Ok(updated)
    }

    /// Records a finalized playback session into `analytics_songs`,
    /// `analytics`, and `listening_history`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn record_playback_session(
        &self,
        record: PlaybackSessionRecord<'_>,
    ) -> Result<(), DatabaseError> {
        let Some(song_id) = extract_song_id(record.song) else {
            warn!("Skipping analytics recording for song without id");
            return Ok(());
        };

        let song_duration = record
            .song
            .song
            .as_ref()
            .and_then(|inner| inner.duration.as_ref())
            .map(|dur| dur.seconds as f64 + dur.nanos as f64 / 1_000_000_000.0);

        let counted_play = record.listened_seconds >= 5.0 || record.completed;
        let play_increment = i64::from(counted_play);
        let complete_increment = i64::from(record.completed);
        let skip_increment = i64::from(record.skipped);
        let replay_increment = i64::from(record.replayed);
        let last_played_at = counted_play.then_some(record.started_at);
        let last_skipped_at = record.skipped.then_some(record.started_at);
        let source_str = playback_source_to_str(record.source);

        let mut transaction = self
            .pools
            .write
            .begin()
            .await
            .map_err(DatabaseError::Query)?;

        upsert_analytics_song(&mut transaction, song_id, record.song, record.started_at).await?;

        sqlx::query(
            "INSERT INTO analytics (
                 song_id, play_count, play_time, skip_count, complete_count,
                 last_played_at, last_skipped_at, replay_count
             )
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(song_id) DO UPDATE SET
                 play_count = play_count + excluded.play_count,
                 play_time = play_time + excluded.play_time,
                 skip_count = skip_count + excluded.skip_count,
                 complete_count = complete_count + excluded.complete_count,
                 last_played_at = COALESCE(MAX(last_played_at, excluded.last_played_at), last_played_at, excluded.last_played_at),
                 last_skipped_at = COALESCE(MAX(last_skipped_at, excluded.last_skipped_at), last_skipped_at, excluded.last_skipped_at),
                 replay_count = replay_count + excluded.replay_count",
        )
        .bind(song_id)
        .bind(play_increment)
        .bind(record.listened_seconds)
        .bind(skip_increment)
        .bind(complete_increment)
        .bind(last_played_at)
        .bind(last_skipped_at)
        .bind(replay_increment)
        .execute(&mut *transaction)
        .await
        .map_err(DatabaseError::Query)?;

        sqlx::query(
            "INSERT INTO listening_history (
                 song_id, started_at, listened_seconds, song_duration,
                 completed, skipped, source, session_id, replayed
             )
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )
        .bind(song_id)
        .bind(record.started_at)
        .bind(record.listened_seconds)
        .bind(song_duration)
        .bind(complete_increment)
        .bind(skip_increment)
        .bind(source_str)
        .bind(record.session_id)
        .bind(replay_increment)
        .execute(&mut *transaction)
        .await
        .map_err(DatabaseError::Query)?;

        transaction.commit().await.map_err(DatabaseError::Query)?;
        Ok(())
    }

    /// Sets explicit user feedback (`-1`, `0`, or `1`) on a song.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn set_song_feedback(
        &self,
        song: &Song,
        feedback: i32,
        timestamp: i64,
    ) -> Result<(), DatabaseError> {
        let Some(song_id) = extract_song_id(song) else {
            warn!("Skipping song feedback update for song without id");
            return Ok(());
        };
        let dismissed_at = (feedback < 0).then_some(timestamp);

        let mut transaction = self
            .pools
            .write
            .begin()
            .await
            .map_err(DatabaseError::Query)?;

        upsert_analytics_song(&mut transaction, song_id, song, timestamp).await?;

        sqlx::query(
            "INSERT INTO analytics (song_id, feedback, dismissed_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(song_id) DO UPDATE SET
                 feedback = excluded.feedback,
                 dismissed_at = excluded.dismissed_at",
        )
        .bind(song_id)
        .bind(feedback)
        .bind(dismissed_at)
        .execute(&mut *transaction)
        .await
        .map_err(DatabaseError::Query)?;

        transaction.commit().await.map_err(DatabaseError::Query)?;
        Ok(())
    }

    /// Increments `playlist_add_count` for a user-initiated playlist addition.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn record_playlist_add(
        &self,
        song: &Song,
        timestamp: i64,
    ) -> Result<(), DatabaseError> {
        let Some(song_id) = extract_song_id(song) else {
            warn!("Skipping playlist add analytics for song without id");
            return Ok(());
        };

        let mut transaction = self
            .pools
            .write
            .begin()
            .await
            .map_err(DatabaseError::Query)?;

        upsert_analytics_song(&mut transaction, song_id, song, timestamp).await?;

        sqlx::query(
            "INSERT INTO analytics (song_id, playlist_add_count)
             VALUES (?1, 1)
             ON CONFLICT(song_id) DO UPDATE SET
                 playlist_add_count = playlist_add_count + 1",
        )
        .bind(song_id)
        .execute(&mut *transaction)
        .await
        .map_err(DatabaseError::Query)?;

        transaction.commit().await.map_err(DatabaseError::Query)?;
        Ok(())
    }

    /// Returns the most recent `(session_id, started_at)` pair from
    /// `listening_history`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_library_counts(&self) -> Result<LibraryCounts, DatabaseError> {
        sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM listening_history) AS plays, \
             (SELECT COUNT(*) FROM allsongs) AS songs, \
             (SELECT COUNT(*) FROM playlist_bridge) AS playlist_songs",
        )
        .fetch_one(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_latest_listening_session(&self) -> Result<Option<(i64, i64)>, DatabaseError> {
        let row = sqlx::query(
            "SELECT session_id, started_at FROM listening_history \
             WHERE session_id IS NOT NULL ORDER BY started_at DESC, id DESC LIMIT 1",
        )
        .fetch_optional(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)?;

        Ok(row.map(|r| (r.get("session_id"), r.get("started_at"))))
    }

    /// Returns `(song_ids, normalized_title_artist_keys)` for dismissed,
    /// skipped, and recent tracks.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_suppressed_songs(
        &self,
        recent_since_ts: i64,
    ) -> Result<(Vec<String>, Vec<String>), DatabaseError> {
        let rows = sqlx::query(
            "SELECT sub.song_id, s.song_data
             FROM (
                 SELECT song_id, MAX(priority) AS priority, MAX(sort_ts) AS sort_ts
                 FROM (
                     SELECT song_id, 3 AS priority, COALESCE(dismissed_at, 0) AS sort_ts
                     FROM analytics
                     WHERE feedback < 0
                     UNION ALL
                     SELECT song_id, 2 AS priority, COALESCE(last_skipped_at, 0) AS sort_ts
                     FROM analytics
                     WHERE skip_count >= 3 AND complete_count = 0
                     UNION ALL
                     SELECT song_id, 1 AS priority, MAX(started_at) AS sort_ts
                     FROM listening_history
                     WHERE started_at >= ?1
                     GROUP BY song_id
                 )
                 GROUP BY song_id
             ) sub
             LEFT JOIN analytics_songs s ON s.song_id = sub.song_id
             ORDER BY sub.priority DESC, sub.sort_ts DESC, sub.song_id ASC",
        )
        .bind(recent_since_ts)
        .fetch_all(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)?;

        let mut song_ids = Vec::with_capacity(rows.len());
        let mut title_artist_keys = Vec::new();
        let mut seen_keys = HashSet::new();

        for row in rows {
            let song_id: String = row.get("song_id");
            song_ids.push(song_id);
            let song_data: Option<Vec<u8>> = row.get("song_data");
            if let Some(song) = decode_song(song_data.as_deref())
                && let Some(key) = song_title_artist_key(&song)
                && seen_keys.insert(key.clone())
            {
                title_artist_keys.push(key);
            }
        }

        Ok((song_ids, title_artist_keys))
    }

    /// Returns playable high-affinity tracks not played since
    /// `stale_before_ts`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_rediscover_songs(
        &self,
        stale_before_ts: i64,
        limit: u32,
        active_extensions: &HashSet<String>,
    ) -> Result<Vec<Song>, DatabaseError> {
        let now_ts = current_unix_timestamp();
        let max_results = limit.clamp(1, 200) as usize;
        let fetch_limit = (max_results.saturating_mul(4)).max(50) as i64;

        let mut query_builder: QueryBuilder<'_, Sqlite> = QueryBuilder::new("SELECT s.song_data, ");
        push_affinity_expr(
            &mut query_builder,
            now_ts,
            AffinityColumns {
                complete: "a.complete_count",
                playlist_add: "a.playlist_add_count",
                replay: "a.replay_count",
                feedback: "a.feedback",
                skip: "a.skip_count",
                last_played: "a.last_played_at",
            },
        );
        query_builder
            .push(
                " AS affinity_score \
                 FROM analytics a \
                 INNER JOIN analytics_songs s ON s.song_id = a.song_id \
                 WHERE a.feedback >= 0 \
                   AND (a.play_count >= 2 OR a.complete_count >= 1) \
                   AND a.skip_count < a.complete_count \
                   AND a.last_played_at IS NOT NULL \
                   AND a.last_played_at <= ",
            )
            .push_bind(stale_before_ts);
        push_rediscover_active_extensions_filter(&mut query_builder, active_extensions);
        query_builder
            .push(" ORDER BY affinity_score DESC, a.play_time DESC, a.song_id ASC LIMIT ")
            .push_bind(fetch_limit);

        let rows = query_builder
            .build()
            .fetch_all(&self.pools.read)
            .await
            .map_err(DatabaseError::Query)?;

        let mut playable = Vec::with_capacity(max_results);
        for row in rows {
            if playable.len() >= max_results {
                break;
            }
            let song_data: Vec<u8> = row.get("song_data");
            if let Some(song) = decode_song(Some(&song_data))
                && is_rediscover_song_playable(&song, active_extensions)
            {
                playable.push(song);
            }
        }
        Ok(playable)
    }

    /// Queries paginated song analytics with SQL-pushed filtering, sorting, and
    /// totals.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_song_analytics(
        &self,
        options: AnalyticsQueryOptions,
    ) -> Result<PagedSongAnalytics, DatabaseError> {
        let now_ts = current_unix_timestamp();
        let (limit, offset) = parse_pagination(&options);

        let mut count_query: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            "SELECT COUNT(*) AS total_count, COALESCE(SUM(m.play_time), 0.0) AS total_listen_time FROM (",
        );
        push_song_metrics_subquery(&mut count_query, &options, now_ts);
        count_query.push(") m");

        let summary_row = count_query
            .build()
            .fetch_one(&self.pools.read)
            .await
            .map_err(DatabaseError::Query)?;
        let total_count = summary_row.get::<i64, _>("total_count").max(0) as u64;
        let total_listen_time: f64 = summary_row.get("total_listen_time");

        let mut page_query: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            "SELECT m.song_id, m.play_count, m.play_time, m.skip_count, m.complete_count, \
             m.last_played_at, m.last_skipped_at, m.playlist_add_count, m.replay_count, \
             m.feedback, m.affinity_score, s.song_data FROM (",
        );
        push_song_metrics_subquery(&mut page_query, &options, now_ts);
        page_query.push(") m LEFT JOIN analytics_songs s ON s.song_id = m.song_id");
        page_query.push(song_metrics_order_by(options.sort_by));
        page_query
            .push(" LIMIT ")
            .push_bind(limit as i64)
            .push(" OFFSET ")
            .push_bind(offset as i64);

        let rows = page_query
            .build()
            .fetch_all(&self.pools.read)
            .await
            .map_err(DatabaseError::Query)?;

        let songs: Vec<SongAnalytics> = rows
            .into_iter()
            .map(|row| {
                let song_data: Option<Vec<u8>> = row.get("song_data");
                SongAnalytics {
                    song_id: row.get("song_id"),
                    play_count: row.get("play_count"),
                    play_time: row.get("play_time"),
                    skip_count: row.get("skip_count"),
                    complete_count: row.get("complete_count"),
                    last_played_at: row.get("last_played_at"),
                    last_skipped_at: row.get("last_skipped_at"),
                    song: decode_song(song_data.as_deref()),
                    playlist_add_count: row.get("playlist_add_count"),
                    replay_count: row.get("replay_count"),
                    feedback: row.get("feedback"),
                    affinity_score: row.get("affinity_score"),
                }
            })
            .collect();

        let next_page_token = compute_next_page_token(offset, songs.len(), total_count);
        Ok(PagedSongAnalytics {
            total_listen_time,
            songs,
            next_page_token,
            total_count,
        })
    }

    /// Fetches all SQL-filtered song metrics with decoded song snapshots for
    /// aggregation.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_filtered_songs_for_aggregation(
        &self,
        options: &AnalyticsQueryOptions,
    ) -> Result<Vec<FilteredSongMetricRow>, DatabaseError> {
        let now_ts = current_unix_timestamp();
        let mut query_builder: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            "SELECT m.play_count, m.play_time, m.skip_count, m.complete_count, \
             m.last_played_at, m.playlist_add_count, m.replay_count, m.affinity_score, \
             m.song_extension, s.song_data FROM (",
        );
        push_song_metrics_subquery(&mut query_builder, options, now_ts);
        query_builder.push(") m INNER JOIN analytics_songs s ON s.song_id = m.song_id");

        let rows = query_builder
            .build()
            .fetch_all(&self.pools.read)
            .await
            .map_err(DatabaseError::Query)?;

        Ok(rows
            .into_iter()
            .filter_map(|row| {
                let song_data: Vec<u8> = row.get("song_data");
                let song = decode_song(Some(&song_data))?;
                Some(FilteredSongMetricRow {
                    play_count: row.get("play_count"),
                    play_time: row.get("play_time"),
                    skip_count: row.get("skip_count"),
                    complete_count: row.get("complete_count"),
                    last_played_at: row.get("last_played_at"),
                    playlist_add_count: row.get("playlist_add_count"),
                    replay_count: row.get("replay_count"),
                    affinity_score: row.get("affinity_score"),
                    song_extension: row.get("song_extension"),
                    song,
                })
            })
            .collect())
    }

    /// Aggregates top artists with cross-provider merging by normalized name.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_top_artists(
        &self,
        options: AnalyticsQueryOptions,
    ) -> Result<PagedArtistAnalytics, DatabaseError> {
        let rows = self.fetch_filtered_songs_for_aggregation(&options).await?;
        let (artists, next_page_token, total_count) = aggregate_top_artists(&rows, &options);
        Ok(PagedArtistAnalytics {
            artists,
            next_page_token,
            total_count,
        })
    }

    /// Aggregates top genres with cross-provider merging by normalized slug.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_top_genres(
        &self,
        options: AnalyticsQueryOptions,
    ) -> Result<PagedGenreAnalytics, DatabaseError> {
        let rows = self.fetch_filtered_songs_for_aggregation(&options).await?;
        let (genres, next_page_token, total_count) = aggregate_top_genres(&rows, &options);
        Ok(PagedGenreAnalytics {
            genres,
            next_page_token,
            total_count,
        })
    }

    /// Queries paginated listening history with SQL-pushed filtering and
    /// page-only decoding.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_listening_history(
        &self,
        options: AnalyticsQueryOptions,
    ) -> Result<PagedListeningHistory, DatabaseError> {
        let (limit, offset) = parse_pagination(&options);

        let mut count_query: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            "SELECT COUNT(*) AS total_count FROM listening_history h \
             LEFT JOIN analytics_songs s ON s.song_id = h.song_id",
        );
        push_listening_history_filters(&mut count_query, &options);

        let total_count = count_query
            .build()
            .fetch_one(&self.pools.read)
            .await
            .map_err(DatabaseError::Query)?
            .get::<i64, _>("total_count")
            .max(0) as u64;

        let mut page_query: QueryBuilder<'_, Sqlite> = QueryBuilder::new(
            "SELECT h.id, h.song_id, h.started_at, h.listened_seconds, h.song_duration, \
             h.completed, h.skipped, h.source, h.session_id, h.replayed, s.song_data \
             FROM listening_history h \
             LEFT JOIN analytics_songs s ON s.song_id = h.song_id",
        );
        push_listening_history_filters(&mut page_query, &options);
        page_query
            .push(" ORDER BY h.started_at DESC, h.id DESC LIMIT ")
            .push_bind(limit as i64)
            .push(" OFFSET ")
            .push_bind(offset as i64);

        let rows = page_query
            .build()
            .fetch_all(&self.pools.read)
            .await
            .map_err(DatabaseError::Query)?;

        let entries: Vec<ListeningHistoryEntry> = rows
            .into_iter()
            .map(|row| {
                let song_data: Option<Vec<u8>> = row.get("song_data");
                let completed: i64 = row.get("completed");
                let skipped: i64 = row.get("skipped");
                let replayed: i64 = row.get("replayed");
                let source_str: String = row.get("source");
                ListeningHistoryEntry {
                    id: row.get("id"),
                    song_id: row.get("song_id"),
                    started_at: row.get("started_at"),
                    listened_seconds: row.get("listened_seconds"),
                    song_duration: row.get("song_duration"),
                    completed: completed != 0,
                    skipped: skipped != 0,
                    song: decode_song(song_data.as_deref()),
                    source: playback_source_from_str(&source_str) as i32,
                    session_id: row.get("session_id"),
                    replayed: replayed != 0,
                }
            })
            .collect();

        let next_page_token = compute_next_page_token(offset, entries.len(), total_count);
        Ok(PagedListeningHistory {
            entries,
            next_page_token,
            total_count,
        })
    }
}
