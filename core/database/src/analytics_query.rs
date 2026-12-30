use std::{
    collections::HashSet,
    time::{SystemTime, UNIX_EPOCH},
};

use prost::Message;
use songs_proto::moosync::types::{AnalyticsQueryOptions, AnalyticsSortBy, PlaybackSource, Song};
use sqlx::{QueryBuilder, Sqlite};
use tracing::warn;
use types::recommendations::playback_source_to_str;

/// Returns the current UNIX timestamp in seconds.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn current_unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|dur| dur.as_secs() as i64)
        .unwrap_or(0)
}

/// Decodes a protobuf `Song` snapshot from `analytics_songs.song_data`.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn decode_song(bytes: Option<&[u8]>) -> Option<Song> {
    let raw = bytes?;
    Song::decode(raw)
        .map_err(|err| warn!("Failed to decode analytics song snapshot: {:?}", err))
        .ok()
}

/// Extracts a non-empty song ID from a `Song`.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn extract_song_id(song: &Song) -> Option<&str> {
    song.song
        .as_ref()
        .and_then(|inner| inner.id.as_deref())
        .filter(|id| !id.is_empty())
}

/// Extracts a non-empty extension package name from a `Song`.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn extract_song_extension(song: &Song) -> Option<&str> {
    song.song
        .as_ref()
        .and_then(|inner| inner.extension.as_deref())
        .filter(|ext| !ext.is_empty())
}

/// Parses clamped `(limit, offset)` pagination bounds from query options.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn parse_pagination(options: &AnalyticsQueryOptions) -> (u32, u64) {
    let limit = options.limit.unwrap_or(50).clamp(1, 500);
    let offset = options
        .page_token
        .as_deref()
        .and_then(|token| token.parse::<u64>().ok())
        .unwrap_or(0);
    (limit, offset)
}

/// Builds the next page token when more rows remain beyond the current page.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn compute_next_page_token(
    offset: u64,
    returned: usize,
    total_count: u64,
) -> Option<String> {
    let next_offset = offset.saturating_add(returned as u64);
    if next_offset < total_count {
        Some(next_offset.to_string())
    } else {
        None
    }
}

/// Converts query source enums to SQLite string values.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn extract_source_filters(options: &AnalyticsQueryOptions) -> Vec<&'static str> {
    options
        .sources
        .iter()
        .filter_map(|raw| PlaybackSource::try_from(*raw).ok())
        .map(playback_source_to_str)
        .collect()
}

/// Column expressions used to compute the SQLite affinity score.
pub(crate) struct AffinityColumns {
    pub(crate) complete: &'static str,
    pub(crate) playlist_add: &'static str,
    pub(crate) replay: &'static str,
    pub(crate) feedback: &'static str,
    pub(crate) skip: &'static str,
    pub(crate) last_played: &'static str,
}

/// Appends the pure-arithmetic SQLite affinity expression for the given
/// columns.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn push_affinity_expr(
    query_builder: &mut QueryBuilder<'_, Sqlite>,
    now_ts: i64,
    columns: AffinityColumns,
) {
    query_builder
        .push("(")
        .push(columns.complete)
        .push(" * 2.0 + ")
        .push(columns.playlist_add)
        .push(" * 3.0 + ")
        .push(columns.replay)
        .push(" * 1.5 + (CASE WHEN ")
        .push(columns.feedback)
        .push(" > 0 THEN 4.0 ELSE 0.0 END) - ")
        .push(columns.skip)
        .push(" * 1.5) * (1.0 / (1.0 + MAX(0.0, (")
        .push_bind(now_ts)
        .push(" - COALESCE(")
        .push(columns.last_played)
        .push(", 0)) / 86400.0) / 30.0))");
}

/// Appends shared `listening_history` timestamp, skip, and source predicates.
#[tracing::instrument(level = "trace", skip_all)]
fn push_history_where_clauses(
    query_builder: &mut QueryBuilder<'_, Sqlite>,
    options: &AnalyticsQueryOptions,
    source_filters: &[&'static str],
) {
    if let Some(since) = options.since_timestamp {
        query_builder.push(" AND h.started_at >= ").push_bind(since);
    }
    if let Some(until) = options.until_timestamp {
        query_builder.push(" AND h.started_at <= ").push_bind(until);
    }
    if options.exclude_skipped == Some(true) {
        query_builder.push(" AND h.skipped = 0");
    }
    if !source_filters.is_empty() {
        query_builder.push(" AND h.source IN (");
        let mut separated = query_builder.separated(", ");
        for source in source_filters {
            separated.push_bind(*source);
        }
        separated.push_unseparated(")");
    }
}

/// Appends the history-backed song-metrics subquery when time/source filters
/// apply.
#[tracing::instrument(level = "trace", skip_all)]
fn push_history_song_metrics_subquery(
    query_builder: &mut QueryBuilder<'_, Sqlite>,
    options: &AnalyticsQueryOptions,
    source_filters: &[&'static str],
    now_ts: i64,
) {
    query_builder.push(
        "SELECT agg.song_id, agg.play_count, agg.play_time, agg.skip_count, \
         agg.complete_count, agg.last_played_at, agg.last_skipped_at, \
         COALESCE(a.playlist_add_count, 0) AS playlist_add_count, \
         agg.replay_count, COALESCE(a.feedback, 0) AS feedback, ",
    );
    push_affinity_expr(
        query_builder,
        now_ts,
        AffinityColumns {
            complete: "agg.complete_count",
            playlist_add: "COALESCE(a.playlist_add_count, 0)",
            replay: "agg.replay_count",
            feedback: "COALESCE(a.feedback, 0)",
            skip: "agg.skip_count",
            last_played: "agg.last_played_at",
        },
    );
    query_builder.push(
        " AS affinity_score, s.extension AS song_extension FROM ( \
         SELECT h.song_id, \
         SUM(CASE WHEN h.listened_seconds >= 5.0 OR h.completed = 1 THEN 1 ELSE 0 END) AS play_count, \
         SUM(h.listened_seconds) AS play_time, \
         SUM(h.skipped) AS skip_count, \
         SUM(h.completed) AS complete_count, \
         SUM(h.replayed) AS replay_count, \
         MAX(CASE WHEN h.listened_seconds >= 5.0 OR h.completed = 1 THEN h.started_at ELSE NULL END) AS last_played_at, \
         MAX(CASE WHEN h.skipped = 1 THEN h.started_at ELSE NULL END) AS last_skipped_at \
         FROM listening_history h WHERE 1=1",
    );
    push_history_where_clauses(query_builder, options, source_filters);
    query_builder.push(
        " GROUP BY h.song_id) agg \
         LEFT JOIN analytics a ON a.song_id = agg.song_id \
         LEFT JOIN analytics_songs s ON s.song_id = agg.song_id WHERE 1=1",
    );
    push_outer_song_filters(
        query_builder,
        options,
        "COALESCE(a.feedback, 0)",
        "agg.play_count",
        "agg.complete_count",
    );
}

/// Appends the shared song-metrics subquery with all SQL-level filters applied.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn push_song_metrics_subquery(
    query_builder: &mut QueryBuilder<'_, Sqlite>,
    options: &AnalyticsQueryOptions,
    now_ts: i64,
) {
    let source_filters = extract_source_filters(options);
    let use_history = options.since_timestamp.is_some()
        || options.until_timestamp.is_some()
        || !source_filters.is_empty()
        || options.exclude_skipped == Some(true);

    if use_history {
        push_history_song_metrics_subquery(query_builder, options, &source_filters, now_ts);
        return;
    }

    query_builder.push(
        "SELECT a.song_id, a.play_count, a.play_time, a.skip_count, a.complete_count, \
         a.last_played_at, a.last_skipped_at, a.playlist_add_count, a.replay_count, \
         a.feedback, ",
    );
    push_affinity_expr(
        query_builder,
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
    query_builder.push(
        " AS affinity_score, s.extension AS song_extension \
         FROM analytics a \
         LEFT JOIN analytics_songs s ON s.song_id = a.song_id WHERE 1=1",
    );
    push_outer_song_filters(
        query_builder,
        options,
        "a.feedback",
        "a.play_count",
        "a.complete_count",
    );
}

/// Appends extension, dismissal, and minimum completion rate filters.
#[tracing::instrument(level = "trace", skip_all)]
fn push_outer_song_filters(
    query_builder: &mut QueryBuilder<'_, Sqlite>,
    options: &AnalyticsQueryOptions,
    feedback_expr: &str,
    play_count_expr: &str,
    complete_count_expr: &str,
) {
    if let Some(ref extension) = options.extension {
        if extension.is_empty() {
            query_builder.push(" AND (s.extension IS NULL OR s.extension = '')");
        } else {
            query_builder
                .push(" AND s.extension = ")
                .push_bind(extension.clone());
        }
    }
    if options.exclude_dismissed == Some(true) {
        query_builder
            .push(" AND ")
            .push(feedback_expr)
            .push(" >= 0");
    }
    if let Some(min_rate) = options.min_completion_rate {
        query_builder
            .push(" AND (CASE WHEN ")
            .push(play_count_expr)
            .push(" > 0 THEN CAST(")
            .push(complete_count_expr)
            .push(" AS REAL) / CAST(")
            .push(play_count_expr)
            .push(" AS REAL) ELSE 0.0 END) >= ")
            .push_bind(min_rate);
    }
}

/// Returns the SQL `ORDER BY` clause for a song metrics query.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn song_metrics_order_by(sort_by: Option<i32>) -> &'static str {
    match sort_by.and_then(|val| AnalyticsSortBy::try_from(val).ok()) {
        Some(AnalyticsSortBy::PlayCount) => {
            " ORDER BY m.play_count DESC, m.play_time DESC, m.song_id ASC"
        }
        Some(AnalyticsSortBy::LastPlayed) => {
            " ORDER BY COALESCE(m.last_played_at, 0) DESC, m.play_time DESC, m.song_id ASC"
        }
        Some(AnalyticsSortBy::CompletionRate) => {
            " ORDER BY (CASE WHEN m.play_count > 0 \
             THEN CAST(m.complete_count AS REAL) / CAST(m.play_count AS REAL) ELSE 0.0 END) DESC, \
             m.play_time DESC, m.song_id ASC"
        }
        Some(AnalyticsSortBy::Affinity) => {
            " ORDER BY m.affinity_score DESC, m.play_time DESC, m.song_id ASC"
        }
        Some(AnalyticsSortBy::PlayTime) | None => {
            " ORDER BY m.play_time DESC, m.play_count DESC, m.song_id ASC"
        }
    }
}

/// Appends shared listening-history filters to a `QueryBuilder`.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn push_listening_history_filters(
    query_builder: &mut QueryBuilder<'_, Sqlite>,
    options: &AnalyticsQueryOptions,
) {
    let source_filters = extract_source_filters(options);
    if options.exclude_dismissed == Some(true) {
        query_builder.push(" LEFT JOIN analytics a ON a.song_id = h.song_id");
    }
    query_builder.push(" WHERE 1=1");
    push_history_where_clauses(query_builder, options, &source_filters);
    if let Some(ref extension) = options.extension {
        if extension.is_empty() {
            query_builder.push(" AND (s.extension IS NULL OR s.extension = '')");
        } else {
            query_builder
                .push(" AND s.extension = ")
                .push_bind(extension.clone());
        }
    }
    if options.exclude_dismissed == Some(true) {
        query_builder.push(" AND COALESCE(a.feedback, 0) >= 0");
    }
}

/// Appends the active-extension filter for Rediscover candidates.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn push_rediscover_active_extensions_filter(
    query_builder: &mut QueryBuilder<'_, Sqlite>,
    active_extensions: &HashSet<String>,
) {
    if active_extensions.is_empty() {
        query_builder.push(" AND (s.extension IS NULL OR s.extension = '')");
        return;
    }

    let mut sorted_extensions: Vec<&str> = active_extensions.iter().map(String::as_str).collect();
    sorted_extensions.sort_unstable();
    query_builder.push(" AND (s.extension IS NULL OR s.extension = '' OR s.extension IN (");
    let mut separated = query_builder.separated(", ");
    for extension in sorted_extensions {
        separated.push_bind(extension.to_string());
    }
    separated.push_unseparated("))");
}
