use std::collections::HashMap;

use prost::Message;
use songs_proto::moosync::types::{
    AllAnalytics, AnalyticsQueryOptions, AnalyticsSortBy, ArtistAnalytics, GenreAnalytics,
    ListeningHistoryEntry, Song, SongAnalytics, all_analytics::SongListenTime,
};
use sqlx::Row;
use tracing::{info, trace, warn};

use crate::{error::DatabaseError, pool::DbPools};

#[derive(Debug, Clone)]
pub struct PagedSongAnalytics {
    pub total_listen_time: f64,
    pub songs: Vec<SongAnalytics>,
    pub next_page_token: Option<String>,
    pub total_count: u64,
}

#[derive(Debug, Clone)]
pub struct PagedArtistAnalytics {
    pub artists: Vec<ArtistAnalytics>,
    pub next_page_token: Option<String>,
    pub total_count: u64,
}

#[derive(Debug, Clone)]
pub struct PagedGenreAnalytics {
    pub genres: Vec<GenreAnalytics>,
    pub next_page_token: Option<String>,
    pub total_count: u64,
}

#[derive(Debug, Clone)]
pub struct PagedListeningHistory {
    pub entries: Vec<ListeningHistoryEntry>,
    pub next_page_token: Option<String>,
    pub total_count: u64,
}

#[tracing::instrument(level = "trace", skip_all)]
fn decode_song(bytes: Option<&[u8]>) -> Option<Song> {
    let raw = bytes?;
    Song::decode(raw)
        .map_err(|err| warn!("Failed to decode analytics song snapshot: {:?}", err))
        .ok()
}

#[tracing::instrument(level = "trace", skip_all)]
fn paginate<T>(items: Vec<T>, options: &AnalyticsQueryOptions) -> (Vec<T>, Option<String>, u64) {
    let total_count = items.len() as u64;
    let limit = options.limit.unwrap_or(50).clamp(1, 500) as usize;
    let offset = options
        .page_token
        .as_deref()
        .and_then(|token| token.parse::<usize>().ok())
        .unwrap_or(0)
        .min(items.len());

    let page: Vec<T> = items.into_iter().skip(offset).take(limit).collect();
    let next_offset = offset + page.len();
    let next_page_token = if next_offset < total_count as usize {
        Some(next_offset.to_string())
    } else {
        None
    };
    (page, next_page_token, total_count)
}

#[tracing::instrument(level = "trace", skip_all)]
fn completion_rate(complete_count: i64, play_count: i64) -> f64 {
    if play_count <= 0 {
        return 0.0;
    }
    complete_count as f64 / play_count as f64
}

#[tracing::instrument(level = "trace", skip_all)]
fn sort_by_metrics<T, F>(items: &mut [T], sort_by: Option<i32>, metrics: F)
where
    F: Fn(&T) -> (i64, f64, i64, Option<i64>),
{
    let sort = sort_by.and_then(|val| AnalyticsSortBy::try_from(val).ok());
    items.sort_by(|left, right| {
        let (l_plays, l_time, l_complete, l_last) = metrics(left);
        let (r_plays, r_time, r_complete, r_last) = metrics(right);
        match sort {
            Some(AnalyticsSortBy::PlayCount) => r_plays
                .cmp(&l_plays)
                .then_with(|| r_time.total_cmp(&l_time)),
            Some(AnalyticsSortBy::LastPlayed) => r_last
                .unwrap_or(0)
                .cmp(&l_last.unwrap_or(0))
                .then_with(|| r_time.total_cmp(&l_time)),
            Some(AnalyticsSortBy::CompletionRate) => completion_rate(r_complete, r_plays)
                .total_cmp(&completion_rate(l_complete, l_plays))
                .then_with(|| r_time.total_cmp(&l_time)),
            Some(AnalyticsSortBy::PlayTime) | None => r_time
                .total_cmp(&l_time)
                .then_with(|| r_plays.cmp(&l_plays)),
        }
    });
}

#[tracing::instrument(level = "trace", skip_all)]
fn max_timestamp(left: Option<i64>, right: Option<i64>) -> Option<i64> {
    match (left, right) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

#[derive(Clone)]
pub struct AnalyticsRepository {
    pools: DbPools,
}

impl AnalyticsRepository {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(pools: DbPools) -> Self { Self { pools } }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn increment_play_count(&self, id: &str) -> Result<(), DatabaseError> {
        trace!("Incrementing play count");
        sqlx::query!(
            "INSERT INTO analytics (song_id, play_count, play_time)
             VALUES (?1, 1, 0.0)
             ON CONFLICT(song_id) DO UPDATE SET play_count = play_count + 1",
            id,
        )
        .execute(&self.pools.write)
        .await
        .map_err(DatabaseError::Query)?;

        info!("Incremented play count");
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn increment_play_time(&self, id: &str, duration: f64) -> Result<(), DatabaseError> {
        trace!("Incrementing play time");
        sqlx::query!(
            "INSERT INTO analytics (song_id, play_count, play_time)
             VALUES (?1, 0, ?2)
             ON CONFLICT(song_id) DO UPDATE SET play_time = play_time + excluded.play_time",
            id,
            duration,
        )
        .execute(&self.pools.write)
        .await
        .map_err(DatabaseError::Query)?;

        info!("Incremented playtime");
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_top_listened_songs(&self) -> Result<AllAnalytics, DatabaseError> {
        let rows = sqlx::query!(
            "SELECT song_id, play_time FROM analytics ORDER BY play_time DESC LIMIT 10"
        )
        .fetch_all(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)?;

        let songs = rows
            .into_iter()
            .map(|row| SongListenTime {
                song_id: row.song_id,
                time: row.play_time,
            })
            .collect();

        let total_listen_time: Option<f64> =
            sqlx::query_scalar!("SELECT SUM(play_time) FROM analytics")
                .fetch_one(&self.pools.read)
                .await
                .unwrap_or(Some(0.0));

        Ok(AllAnalytics {
            total_listen_time: total_listen_time.unwrap_or_default(),
            songs,
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn record_playback_session(
        &self,
        song: &Song,
        started_at: i64,
        listened_seconds: f64,
        completed: bool,
        skipped: bool,
    ) -> Result<(), DatabaseError> {
        self.record_playback_session_with_meta(
            song,
            started_at,
            listened_seconds,
            completed,
            skipped,
            false,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn record_playback_session_with_meta(
        &self,
        song: &Song,
        started_at: i64,
        listened_seconds: f64,
        completed: bool,
        skipped: bool,
        replayed: bool,
        playback_origin: Option<&str>,
    ) -> Result<(), DatabaseError> {
        let Some(song_id) = song
            .song
            .as_ref()
            .and_then(|inner| inner.id.as_deref())
            .filter(|id| !id.is_empty())
        else {
            warn!("Skipping analytics recording for song without id");
            return Ok(());
        };

        let song_bytes = song.encode_to_vec();
        let song_duration = song
            .song
            .as_ref()
            .and_then(|inner| inner.duration.as_ref())
            .map(|dur| dur.seconds as f64 + dur.nanos as f64 / 1_000_000_000.0);

        let play_increment = i64::from(listened_seconds >= 5.0);
        let complete_increment = i64::from(completed);
        let skip_increment = i64::from(skipped);
        let replay_increment = i64::from(replayed);
        let origin_value = playback_origin.filter(|origin| !origin.trim().is_empty());
        let last_played_at = (listened_seconds >= 5.0 || completed).then_some(started_at);
        let last_skipped_at = skipped.then_some(started_at);

        let mut tx = self
            .pools
            .write
            .begin()
            .await
            .map_err(DatabaseError::Query)?;

        sqlx::query(
            "INSERT INTO analytics_songs (song_id, song_data, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(song_id) DO UPDATE SET
                 song_data = excluded.song_data,
                 updated_at = excluded.updated_at",
        )
        .bind(song_id)
        .bind(song_bytes)
        .bind(started_at)
        .execute(&mut *tx)
        .await
        .map_err(DatabaseError::Query)?;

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
        .bind(song_id)
        .bind(play_increment)
        .bind(listened_seconds)
        .bind(skip_increment)
        .bind(complete_increment)
        .bind(replay_increment)
        .bind(last_played_at)
        .bind(last_skipped_at)
        .execute(&mut *tx)
        .await
        .map_err(DatabaseError::Query)?;

        sqlx::query(
            "INSERT INTO listening_history (song_id, started_at, listened_seconds, song_duration, completed, skipped, replayed, playback_origin)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )
        .bind(song_id)
        .bind(started_at)
        .bind(listened_seconds)
        .bind(song_duration)
        .bind(complete_increment)
        .bind(skip_increment)
        .bind(replay_increment)
        .bind(origin_value)
        .execute(&mut *tx)
        .await
        .map_err(DatabaseError::Query)?;

        tx.commit().await.map_err(DatabaseError::Query)?;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_song_metrics(
        &self,
        options: &AnalyticsQueryOptions,
    ) -> Result<Vec<SongAnalytics>, DatabaseError> {
        let has_window = options.since_timestamp.is_some() || options.until_timestamp.is_some();
        let rows = if has_window {
            let since = options.since_timestamp.unwrap_or(i64::MIN);
            let until = options.until_timestamp.unwrap_or(i64::MAX);
            sqlx::query(
                "SELECT agg.song_id, agg.play_count, agg.play_time, agg.skip_count, agg.complete_count,
                        agg.replay_count, agg.last_played_at, agg.last_skipped_at, s.song_data
                 FROM (
                     SELECT song_id,
                            SUM(CASE WHEN listened_seconds >= 5.0 THEN 1 ELSE 0 END) AS play_count,
                            SUM(listened_seconds) AS play_time,
                            SUM(skipped) AS skip_count,
                            SUM(completed) AS complete_count,
                            SUM(replayed) AS replay_count,
                            MAX(CASE WHEN listened_seconds >= 5.0 OR completed = 1 THEN started_at ELSE NULL END) AS last_played_at,
                            MAX(CASE WHEN skipped = 1 THEN started_at ELSE NULL END) AS last_skipped_at
                     FROM listening_history
                     WHERE started_at >= ?1 AND started_at <= ?2
                     GROUP BY song_id
                 ) agg
                 LEFT JOIN analytics_songs s ON s.song_id = agg.song_id",
            )
            .bind(since)
            .bind(until)
            .fetch_all(&self.pools.read)
            .await
            .map_err(DatabaseError::Query)?
        } else {
            sqlx::query(
                "SELECT a.song_id, a.play_count, a.play_time, a.skip_count, a.complete_count,
                        a.replay_count, a.last_played_at, a.last_skipped_at, s.song_data
                 FROM analytics a
                 LEFT JOIN analytics_songs s ON s.song_id = a.song_id",
            )
            .fetch_all(&self.pools.read)
            .await
            .map_err(DatabaseError::Query)?
        };

        let mut metrics: Vec<SongAnalytics> = rows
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
                    replay_count: row.get("replay_count"),
                }
            })
            .collect();

        sort_by_metrics(&mut metrics, options.sort_by, |item| {
            (
                item.play_count,
                item.play_time,
                item.complete_count,
                item.last_played_at,
            )
        });
        Ok(metrics)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_song_analytics(
        &self,
        options: AnalyticsQueryOptions,
    ) -> Result<PagedSongAnalytics, DatabaseError> {
        let all_songs = self.fetch_song_metrics(&options).await?;
        let total_listen_time = all_songs.iter().map(|song| song.play_time).sum();
        let (songs, next_page_token, total_count) = paginate(all_songs, &options);

        Ok(PagedSongAnalytics {
            total_listen_time,
            songs,
            next_page_token,
            total_count,
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_top_artists(
        &self,
        options: AnalyticsQueryOptions,
    ) -> Result<PagedArtistAnalytics, DatabaseError> {
        let rows = self.fetch_song_metrics(&options).await?;
        let mut map: HashMap<String, ArtistAnalytics> = HashMap::new();

        for row in &rows {
            let Some(song) = row.song.as_ref() else {
                continue;
            };
            for artist in &song.artists {
                let name = artist
                    .artist_name
                    .as_deref()
                    .filter(|val| !val.is_empty())
                    .unwrap_or("Unknown Artist");
                let id = artist
                    .artist_id
                    .as_deref()
                    .filter(|val| !val.is_empty())
                    .unwrap_or(name);
                let entry = map
                    .entry(id.to_string())
                    .or_insert_with(|| ArtistAnalytics {
                        artist_id: id.to_string(),
                        artist_name: name.to_string(),
                        ..Default::default()
                    });
                entry.play_count += row.play_count;
                entry.play_time += row.play_time;
                entry.skip_count += row.skip_count;
                entry.complete_count += row.complete_count;
                entry.last_played_at = max_timestamp(entry.last_played_at, row.last_played_at);
            }
        }

        let mut items: Vec<ArtistAnalytics> = map.into_values().collect();
        sort_by_metrics(&mut items, options.sort_by, |item| {
            (
                item.play_count,
                item.play_time,
                item.complete_count,
                item.last_played_at,
            )
        });
        let (artists, next_page_token, total_count) = paginate(items, &options);
        Ok(PagedArtistAnalytics {
            artists,
            next_page_token,
            total_count,
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_top_genres(
        &self,
        options: AnalyticsQueryOptions,
    ) -> Result<PagedGenreAnalytics, DatabaseError> {
        let rows = self.fetch_song_metrics(&options).await?;
        let mut map: HashMap<String, GenreAnalytics> = HashMap::new();

        for row in &rows {
            let Some(song) = row.song.as_ref() else {
                continue;
            };
            for genre in &song.genre {
                let name = genre
                    .genre_name
                    .as_deref()
                    .filter(|val| !val.is_empty())
                    .unwrap_or("Unknown Genre");
                let id = genre
                    .genre_id
                    .as_deref()
                    .filter(|val| !val.is_empty())
                    .unwrap_or(name);
                let entry = map.entry(id.to_string()).or_insert_with(|| GenreAnalytics {
                    genre_id: id.to_string(),
                    genre_name: name.to_string(),
                    ..Default::default()
                });
                entry.play_count += row.play_count;
                entry.play_time += row.play_time;
                entry.skip_count += row.skip_count;
                entry.complete_count += row.complete_count;
                entry.last_played_at = max_timestamp(entry.last_played_at, row.last_played_at);
            }
        }

        let mut items: Vec<GenreAnalytics> = map.into_values().collect();
        sort_by_metrics(&mut items, options.sort_by, |item| {
            (
                item.play_count,
                item.play_time,
                item.complete_count,
                item.last_played_at,
            )
        });
        let (genres, next_page_token, total_count) = paginate(items, &options);
        Ok(PagedGenreAnalytics {
            genres,
            next_page_token,
            total_count,
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_listening_history(
        &self,
        options: AnalyticsQueryOptions,
    ) -> Result<PagedListeningHistory, DatabaseError> {
        let since = options.since_timestamp.unwrap_or(i64::MIN);
        let until = options.until_timestamp.unwrap_or(i64::MAX);

        let rows = sqlx::query(
            "SELECT h.id, h.song_id, h.started_at, h.listened_seconds, h.song_duration,
                    h.completed, h.skipped, h.replayed, h.playback_origin, s.song_data
             FROM listening_history h
             LEFT JOIN analytics_songs s ON s.song_id = h.song_id
             WHERE h.started_at >= ?1 AND h.started_at <= ?2
             ORDER BY h.started_at DESC, h.id DESC",
        )
        .bind(since)
        .bind(until)
        .fetch_all(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)?;

        let all_entries: Vec<ListeningHistoryEntry> = rows
            .into_iter()
            .map(|row| {
                let song_data: Option<Vec<u8>> = row.get("song_data");
                let completed: i64 = row.get("completed");
                let skipped: i64 = row.get("skipped");
                let replayed: i64 = row.get("replayed");
                ListeningHistoryEntry {
                    id: row.get("id"),
                    song_id: row.get("song_id"),
                    started_at: row.get("started_at"),
                    listened_seconds: row.get("listened_seconds"),
                    song_duration: row.get("song_duration"),
                    completed: completed != 0,
                    skipped: skipped != 0,
                    song: decode_song(song_data.as_deref()),
                    replayed: replayed != 0,
                    playback_origin: row.get("playback_origin"),
                }
            })
            .collect();

        let (entries, next_page_token, total_count) = paginate(all_entries, &options);
        Ok(PagedListeningHistory {
            entries,
            next_page_token,
            total_count,
        })
    }
}
