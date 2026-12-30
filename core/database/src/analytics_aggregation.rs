use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use songs_proto::moosync::types::{
    AnalyticsQueryOptions, AnalyticsSortBy, ArtistAnalytics, GenreAnalytics, Song,
};
use types::recommendations::{normalize_genre_key, normalize_metadata_text};

use crate::analytics_query::{compute_next_page_token, extract_song_extension, parse_pagination};

/// Decoded song snapshot paired with its SQL-filtered analytics metrics.
pub(crate) struct FilteredSongMetricRow {
    pub(crate) play_count: i64,
    pub(crate) play_time: f64,
    pub(crate) skip_count: i64,
    pub(crate) complete_count: i64,
    pub(crate) last_played_at: Option<i64>,
    pub(crate) playlist_add_count: i64,
    pub(crate) replay_count: i64,
    pub(crate) affinity_score: f64,
    pub(crate) song_extension: Option<String>,
    pub(crate) song: Song,
}

struct MergedEntityMetrics {
    play_count: i64,
    play_time: f64,
    skip_count: i64,
    complete_count: i64,
    playlist_add_count: i64,
    replay_count: i64,
    affinity_score: f64,
    last_played_at: Option<i64>,
    candidates: HashMap<String, CandidateIdentity>,
}

struct CandidateIdentity {
    name: String,
    extension: Option<String>,
    play_time: f64,
}

/// Computes `complete_count / play_count`, returning `0.0` when unplayed.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn completion_rate(complete_count: i64, play_count: i64) -> f64 {
    if play_count <= 0 {
        return 0.0;
    }
    complete_count as f64 / play_count as f64
}

/// Returns the greater of two optional timestamps.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn max_timestamp(left: Option<i64>, right: Option<i64>) -> Option<i64> {
    match (left, right) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// Paginates an in-memory sorted vector using query limit and page token.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn paginate<T>(
    items: Vec<T>,
    options: &AnalyticsQueryOptions,
) -> (Vec<T>, Option<String>, u64) {
    let total_count = items.len() as u64;
    let (limit, raw_offset) = parse_pagination(options);
    let offset = (raw_offset as usize).min(items.len());
    let page: Vec<T> = items
        .into_iter()
        .skip(offset)
        .take(limit as usize)
        .collect();
    let next_page_token = compute_next_page_token(offset as u64, page.len(), total_count);
    (page, next_page_token, total_count)
}

/// Sorts analytics items by `AnalyticsSortBy` with deterministic ID
/// tie-breaking.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn sort_by_metrics<T, F>(items: &mut [T], sort_by: Option<i32>, metrics: F)
where
    F: Fn(&T) -> (i64, f64, i64, Option<i64>, f64, &str),
{
    let sort = sort_by.and_then(|val| AnalyticsSortBy::try_from(val).ok());
    items.sort_by(|left, right| {
        let (l_plays, l_time, l_complete, l_last, l_affinity, l_id) = metrics(left);
        let (r_plays, r_time, r_complete, r_last, r_affinity, r_id) = metrics(right);
        match sort {
            Some(AnalyticsSortBy::PlayCount) => r_plays
                .cmp(&l_plays)
                .then_with(|| r_time.total_cmp(&l_time))
                .then_with(|| l_id.cmp(r_id)),
            Some(AnalyticsSortBy::LastPlayed) => r_last
                .unwrap_or(0)
                .cmp(&l_last.unwrap_or(0))
                .then_with(|| r_time.total_cmp(&l_time))
                .then_with(|| l_id.cmp(r_id)),
            Some(AnalyticsSortBy::CompletionRate) => completion_rate(r_complete, r_plays)
                .total_cmp(&completion_rate(l_complete, l_plays))
                .then_with(|| r_time.total_cmp(&l_time))
                .then_with(|| l_id.cmp(r_id)),
            Some(AnalyticsSortBy::Affinity) => r_affinity
                .total_cmp(&l_affinity)
                .then_with(|| r_time.total_cmp(&l_time))
                .then_with(|| l_id.cmp(r_id)),
            Some(AnalyticsSortBy::PlayTime) | None => r_time
                .total_cmp(&l_time)
                .then_with(|| r_plays.cmp(&l_plays))
                .then_with(|| l_id.cmp(r_id)),
        }
    });
}

/// Picks the deterministic winning `(id, name)` for a merged artist or genre
/// bucket.
#[tracing::instrument(level = "trace", skip_all)]
fn pick_winning_identity(
    candidates: &HashMap<String, CandidateIdentity>,
    preferred_extension: Option<&str>,
) -> (String, String) {
    candidates
        .iter()
        .max_by(|(l_id, left), (r_id, right)| {
            let l_pref =
                preferred_extension.is_some_and(|ext| left.extension.as_deref() == Some(ext));
            let r_pref =
                preferred_extension.is_some_and(|ext| right.extension.as_deref() == Some(ext));
            l_pref
                .cmp(&r_pref)
                .then_with(|| left.play_time.total_cmp(&right.play_time))
                .then_with(|| r_id.cmp(l_id))
        })
        .map(|(id, candidate)| (id.clone(), candidate.name.clone()))
        .unwrap_or_default()
}

/// Accumulates a song's analytics into a merged artist or genre bucket.
#[tracing::instrument(level = "trace", skip_all)]
fn accumulate_entity_metrics(
    map: &mut HashMap<String, MergedEntityMetrics>,
    norm_key: String,
    entity_id: String,
    entity_name: String,
    extension: Option<String>,
    row: &FilteredSongMetricRow,
) {
    let bucket = map.entry(norm_key).or_insert_with(|| MergedEntityMetrics {
        play_count: 0,
        play_time: 0.0,
        skip_count: 0,
        complete_count: 0,
        playlist_add_count: 0,
        replay_count: 0,
        affinity_score: 0.0,
        last_played_at: None,
        candidates: HashMap::new(),
    });
    bucket.play_count += row.play_count;
    bucket.play_time += row.play_time;
    bucket.skip_count += row.skip_count;
    bucket.complete_count += row.complete_count;
    bucket.playlist_add_count += row.playlist_add_count;
    bucket.replay_count += row.replay_count;
    bucket.affinity_score += row.affinity_score;
    bucket.last_played_at = max_timestamp(bucket.last_played_at, row.last_played_at);

    let candidate = bucket
        .candidates
        .entry(entity_id)
        .or_insert_with(|| CandidateIdentity {
            name: entity_name,
            extension,
            play_time: 0.0,
        });
    candidate.play_time += row.play_time;
}

/// Aggregates filtered song metric rows into sorted, paginated
/// `ArtistAnalytics`.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn aggregate_top_artists(
    rows: &[FilteredSongMetricRow],
    options: &AnalyticsQueryOptions,
) -> (Vec<ArtistAnalytics>, Option<String>, u64) {
    let mut map: HashMap<String, MergedEntityMetrics> = HashMap::new();

    for row in rows {
        let mut seen_in_song = HashSet::new();
        for artist in &row.song.artists {
            let name = artist
                .artist_name
                .as_deref()
                .filter(|val| !val.trim().is_empty())
                .unwrap_or("Unknown Artist");
            let norm_key = normalize_metadata_text(name);
            if seen_in_song.insert(norm_key.clone()) {
                let id = artist
                    .artist_id
                    .as_deref()
                    .filter(|val| !val.is_empty())
                    .unwrap_or(name);
                let extension = artist
                    .extension
                    .clone()
                    .filter(|ext| !ext.is_empty())
                    .or_else(|| row.song_extension.clone());

                accumulate_entity_metrics(
                    &mut map,
                    norm_key,
                    id.to_string(),
                    name.to_string(),
                    extension,
                    row,
                );
            }
        }
    }

    let preferred_extension = options.extension.as_deref().filter(|ext| !ext.is_empty());
    let mut items: Vec<ArtistAnalytics> = map
        .into_values()
        .map(|bucket| {
            let (artist_id, artist_name) =
                pick_winning_identity(&bucket.candidates, preferred_extension);
            ArtistAnalytics {
                artist_id,
                artist_name,
                play_count: bucket.play_count,
                play_time: bucket.play_time,
                skip_count: bucket.skip_count,
                complete_count: bucket.complete_count,
                last_played_at: bucket.last_played_at,
                playlist_add_count: bucket.playlist_add_count,
                replay_count: bucket.replay_count,
                affinity_score: bucket.affinity_score,
            }
        })
        .collect();

    sort_by_metrics(&mut items, options.sort_by, |item| {
        (
            item.play_count,
            item.play_time,
            item.complete_count,
            item.last_played_at,
            item.affinity_score,
            item.artist_id.as_str(),
        )
    });
    paginate(items, options)
}

/// Aggregates filtered song metric rows into sorted, paginated
/// `GenreAnalytics`.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn aggregate_top_genres(
    rows: &[FilteredSongMetricRow],
    options: &AnalyticsQueryOptions,
) -> (Vec<GenreAnalytics>, Option<String>, u64) {
    let mut map: HashMap<String, MergedEntityMetrics> = HashMap::new();

    for row in rows {
        let mut seen_in_song = HashSet::new();
        for genre in &row.song.genre {
            let name = genre
                .genre_name
                .as_deref()
                .filter(|val| !val.trim().is_empty())
                .unwrap_or("Unknown Genre");
            let norm_key = normalize_genre_key(name);
            if seen_in_song.insert(norm_key.clone()) {
                let id = genre
                    .genre_id
                    .as_deref()
                    .filter(|val| !val.is_empty())
                    .unwrap_or(name);

                accumulate_entity_metrics(
                    &mut map,
                    norm_key,
                    id.to_string(),
                    name.to_string(),
                    row.song_extension.clone(),
                    row,
                );
            }
        }
    }

    let preferred_extension = options.extension.as_deref().filter(|ext| !ext.is_empty());
    let mut items: Vec<GenreAnalytics> = map
        .into_values()
        .map(|bucket| {
            let (genre_id, genre_name) =
                pick_winning_identity(&bucket.candidates, preferred_extension);
            GenreAnalytics {
                genre_id,
                genre_name,
                play_count: bucket.play_count,
                play_time: bucket.play_time,
                skip_count: bucket.skip_count,
                complete_count: bucket.complete_count,
                last_played_at: bucket.last_played_at,
                playlist_add_count: bucket.playlist_add_count,
                replay_count: bucket.replay_count,
                affinity_score: bucket.affinity_score,
            }
        })
        .collect();

    sort_by_metrics(&mut items, options.sort_by, |item| {
        (
            item.play_count,
            item.play_time,
            item.complete_count,
            item.last_played_at,
            item.affinity_score,
            item.genre_id.as_str(),
        )
    });
    paginate(items, options)
}

/// Checks whether a rediscover candidate is still playable locally or via an
/// active extension.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn is_rediscover_song_playable(
    song: &Song,
    active_extensions: &HashSet<String>,
) -> bool {
    if let Some(extension) = extract_song_extension(song) {
        return active_extensions.contains(extension);
    }
    let Some(inner) = song.song.as_ref() else {
        return false;
    };
    if let Some(path) = inner.path.as_deref().filter(|p| !p.is_empty()) {
        if path.starts_with("content://") {
            return true;
        }
        return Path::new(path).exists();
    }
    inner.url.as_deref().is_some_and(|url| !url.is_empty())
}
