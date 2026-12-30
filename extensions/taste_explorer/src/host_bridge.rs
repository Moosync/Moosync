//! Connects the pure-Rust ML engine to Moosync's host APIs and open music APIs.
//!
//! Responsibilities:
//! - Convert Moosync `Song` / `ListeningHistoryEntry` structs to
//!   `TrackMetadata`.
//! - Load listening history and local library songs via Moosync RPC.
//! - Fetch similar artists, similar recordings, and (in Option 1 Audio ML mode)
//!   AcousticBrainz Essentia features in parallel using the host Tokio pool.
//! - Cache API responses for 7 days so repeated runs feel instant.

use std::collections::{HashMap, HashSet};

use moosync_edk::{
    api::{
        get_listening_history, get_song, host_get_cache, host_set_cache, is_online, unix_timestamp,
    },
    http::{HttpRequest, batch_request_settled},
    info,
    types::{
        Album, AnalyticsQueryOptions, AnalyticsSortBy, Artist, Duration, Genre, GetCacheRequest,
        GetListeningHistoryRequest, GetSongOptions, GetSongRequest, InnerSong, Playlist,
        SetCacheRequest, Song, SongType,
    },
    warn,
};

use crate::engine::{
    clustering::BlendedTaste,
    config::{EngineMode, TasteConfig},
    discovery::{
        ListenBrainzLookup, build_acousticbrainz_highlevel_url, build_lb_artist_top_recordings_url,
        build_lb_lookup_url, build_lb_similar_artists_url, build_lb_similar_recordings_url,
        build_musicbrainz_recording_url, build_musicbrainz_tag_search_url,
        parse_acousticbrainz_highlevel, parse_lb_artist_top_recordings, parse_lb_lookup,
        parse_lb_similar_artists, parse_lb_similar_recordings, parse_musicbrainz_recording,
        parse_musicbrainz_tag_search,
    },
    features::TrackMetadata,
    profiles::{ListeningEvent, PlaybackOrigin},
    ranker::{CandidateSource, CandidateTrack},
};

const USER_AGENT: &str = "Moosync-TasteExplorer/1.0 (https://moosync.app)";
const HTTP_TIMEOUT_MS: u64 = 5_000;
const CACHE_TTL_SECS: u64 = 7 * 24 * 3_600;
const MAX_HISTORY_ENTRIES: usize = 250;
const MAX_LIBRARY_CANDIDATES: usize = 200;
const MAX_SEED_TRACKS: usize = 6;
const MAX_SIMILAR_ARTISTS: usize = 6;
const MAX_ACOUSTIC_FETCHES: usize = 12;

/// Returns the current Unix timestamp from Moosync (in seconds).
pub fn current_timestamp_secs() -> i64 {
    match unix_timestamp() {
        Ok(seconds) => seconds as i64,
        Err(error) => {
            warn!("Failed to read system time from host: {:?}", error);
            1_704_535_200
        }
    }
}

/// Fetches recent listening history from Moosync's SQLite analytics tables.
pub fn load_listening_history() -> Vec<ListeningEvent> {
    let mut events = Vec::new();
    let mut page_token: Option<String> = None;

    while events.len() < MAX_HISTORY_ENTRIES {
        let request = GetListeningHistoryRequest {
            options: Some(AnalyticsQueryOptions {
                limit: Some(100),
                page_token: page_token.clone(),
                sort_by: Some(AnalyticsSortBy::LastPlayed as i32),
                ..Default::default()
            }),
        };

        let response = match get_listening_history(request) {
            Ok(resp) => resp,
            Err(error) => {
                warn!("Could not load listening history: {:?}", error);
                break;
            }
        };

        for entry in response.entries {
            if let Some(song) = entry.song {
                let mut metadata = song_to_metadata(&song);
                if metadata.duration_secs.is_none() {
                    metadata.duration_secs = entry.song_duration;
                }
                events.push(ListeningEvent {
                    track: metadata,
                    started_at_secs: entry.started_at,
                    listened_secs: entry.listened_seconds,
                    completed: entry.completed,
                    skipped: entry.skipped,
                    replayed: false,
                    origin: PlaybackOrigin::Unknown,
                });
            }
        }

        page_token = response.next_page_token;
        if page_token.is_none() {
            break;
        }
    }

    events.truncate(MAX_HISTORY_ENTRIES);
    // Infer replay intent when the same track appears again within 20 minutes
    // (entries are newest-first, so we scan forward to compare with older
    // plays).
    for i in 0..events.len() {
        if events[i].skipped {
            continue;
        }
        let song_id = events[i].track.id.clone();
        let started_at = events[i].started_at_secs;
        let is_repeat = events.iter().skip(i + 1).take(12).any(|older| {
            !older.skipped
                && older.track.id == song_id
                && (started_at - older.started_at_secs).abs() <= 20 * 60
        });
        if is_repeat {
            events[i].replayed = true;
        }
    }
    events
}

/// Loads songs from the user's `"favorites"` playlist (liked via the heart
/// button).
pub fn load_favorite_songs() -> Vec<TrackMetadata> {
    let request = GetSongRequest {
        options: Some(GetSongOptions {
            playlist: Some(Playlist {
                playlist_id: Some("favorites".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        }),
    };
    let response = match get_song(request) {
        Ok(resp) => resp,
        Err(error) => {
            warn!("Could not load favorite songs: {:?}", error);
            return Vec::new();
        }
    };

    response.songs.iter().map(song_to_metadata).collect()
}

/// Loads songs from the user's Moosync library as fallback seeds & candidates.
pub fn load_library_songs() -> Vec<TrackMetadata> {
    let request = GetSongRequest {
        options: Some(GetSongOptions::default()),
    };
    let response = match get_song(request) {
        Ok(resp) => resp,
        Err(error) => {
            warn!("Could not load local library songs: {:?}", error);
            return Vec::new();
        }
    };

    response
        .songs
        .iter()
        .take(MAX_LIBRARY_CANDIDATES)
        .map(song_to_metadata)
        .collect()
}

/// Collects up to `max_count` distinct non-empty cover URLs from favorites,
/// recent listening history, and library songs so Taste Mix cards show real art
/// instead of the default music note placeholder.
pub fn collect_sample_cover_urls(max_count: usize) -> Vec<String> {
    if max_count == 0 {
        return Vec::new();
    }
    let mut covers = Vec::new();
    for track in load_favorite_songs() {
        push_unique_cover(&mut covers, track.cover_url, max_count);
    }
    if covers.len() < max_count {
        for event in load_listening_history() {
            push_unique_cover(&mut covers, event.track.cover_url, max_count);
        }
    }
    if covers.len() < max_count {
        for track in load_library_songs() {
            push_unique_cover(&mut covers, track.cover_url, max_count);
        }
    }
    covers
}

fn push_unique_cover(covers: &mut Vec<String>, candidate: Option<String>, max_count: usize) {
    if covers.len() >= max_count {
        return;
    }
    if let Some(url) = candidate {
        let trimmed = url.trim();
        if !trimmed.is_empty() && !covers.iter().any(|existing| existing == trimmed) {
            covers.push(trimmed.to_string());
        }
    }
}

/// Converts a Moosync protobuf `Song` into our engine's `TrackMetadata`.
pub fn song_to_metadata(song: &Song) -> TrackMetadata {
    let inner = song.song.as_ref();
    let title = inner
        .and_then(|s| s.title.as_deref())
        .unwrap_or("Unknown Title")
        .to_string();
    let artists: Vec<String> = song
        .artists
        .iter()
        .filter_map(|artist| artist.artist_name.clone())
        .collect();
    let id = inner
        .and_then(|s| s.id.clone())
        .unwrap_or_else(|| format!("local::{}::{}", artists.join(","), title));
    let genres: Vec<String> = song
        .genre
        .iter()
        .filter_map(|genre| genre.genre_name.clone())
        .collect();
    let year = inner
        .and_then(|s| s.year.as_deref().or(s.date.as_deref()))
        .and_then(|text| text.get(0..4))
        .and_then(|prefix| prefix.parse::<i32>().ok());
    let duration_secs = inner
        .and_then(|s| s.duration.as_ref())
        .map(|duration| duration.seconds as f64 + (duration.nanos as f64) / 1_000_000_000.0);
    let local_path = inner.and_then(|s| s.path.clone());
    let is_local = local_path
        .as_deref()
        .is_some_and(|path| !path.trim().is_empty())
        && inner
            .map(|s| s.r#type == SongType::Local as i32)
            .unwrap_or(false);
    let cover_url = inner
        .and_then(|s| {
            s.song_cover_path_high
                .clone()
                .filter(|path| !path.trim().is_empty())
                .or_else(|| {
                    s.song_cover_path_low
                        .clone()
                        .filter(|path| !path.trim().is_empty())
                })
        })
        .or_else(|| {
            song.album.as_ref().and_then(|album| {
                album
                    .album_coverpath_high
                    .clone()
                    .filter(|path| !path.trim().is_empty())
                    .or_else(|| {
                        album
                            .album_coverpath_low
                            .clone()
                            .filter(|path| !path.trim().is_empty())
                    })
            })
        });

    TrackMetadata {
        id,
        title,
        artists,
        album: song
            .album
            .as_ref()
            .and_then(|album| album.album_name.clone()),
        genres,
        tags: Vec::new(),
        year,
        duration_secs,
        language: None,
        recording_mbid: None,
        artist_mbid: song
            .artists
            .first()
            .and_then(|artist| artist.artist_mbid.clone()),
        acoustic: None,
        collaborative_score: 0.5,
        is_local,
        local_path,
        cover_url,
    }
}

/// Converts a ranked `TrackMetadata` back into a Moosync protobuf `Song`.
///
/// For newly discovered online tracks, we deliberately leave `extension` and
/// `playback_url` as `None`. Moosync's fallback resolver automatically finds a
/// playable stream from whichever playback extension the user has installed.
pub fn metadata_to_song(track: &TrackMetadata) -> Song {
    let duration = track.duration_secs.map(|seconds| Duration {
        seconds: seconds.max(0.0) as i64,
        nanos: ((seconds.max(0.0).fract()) * 1_000_000_000.0) as i32,
    });
    let song_type = if track.is_local {
        SongType::Local as i32
    } else {
        SongType::Url as i32
    };

    Song {
        song: Some(InnerSong {
            id: Some(track.id.clone()),
            title: Some(track.title.clone()),
            path: track.local_path.clone(),
            year: track.year.map(|year| year.to_string()),
            duration,
            r#type: song_type,
            song_cover_path_high: track.cover_url.clone(),
            extension: None,
            playback_url: None,
            ..Default::default()
        }),
        album: track.album.as_ref().map(|album_name| Album {
            album_name: Some(album_name.clone()),
            album_artist: track.artists.first().cloned(),
            ..Default::default()
        }),
        artists: track
            .artists
            .iter()
            .enumerate()
            .map(|(index, artist_name)| Artist {
                artist_name: Some(artist_name.clone()),
                artist_mbid: if index == 0 {
                    track.artist_mbid.clone()
                } else {
                    None
                },
                ..Default::default()
            })
            .collect(),
        genre: track
            .genres
            .iter()
            .map(|genre_name| Genre {
                genre_name: Some(genre_name.clone()),
                ..Default::default()
            })
            .collect(),
    }
}

/// Fetches fresh music discovery candidates from ListenBrainz (and, in Option 1
/// Audio ML mode, AcousticBrainz Essentia audio features).
///
/// Runs all HTTP calls in parallel batches on Moosync's host Tokio runtime and
/// caches responses for 7 days.
pub fn fetch_online_candidates(
    blended: &BlendedTaste,
    config: &TasteConfig,
) -> Vec<CandidateTrack> {
    if !config.online_discovery {
        return Vec::new();
    }
    if !is_online() {
        info!("Taste Explorer: device is offline, using local library clustering only");
        return Vec::new();
    }

    let seed_tracks = select_diverse_seeds(blended);
    let mut candidates = Vec::new();
    if !seed_tracks.is_empty() {
        let (seed_recording_mbids, seed_artist_mbids) = lookup_seed_mbids(&seed_tracks);
        if !seed_recording_mbids.is_empty() || !seed_artist_mbids.is_empty() {
            candidates.extend(fetch_graph_candidates(
                &seed_recording_mbids,
                &seed_artist_mbids,
            ));
        }
    }

    // Also run MusicBrainz tag discovery when explicit genres/mood tags are
    // requested (Smart Playlists) or when listening history is too short to
    // seed collaborative filtering.
    if !blended.requested_tags.is_empty() || candidates.is_empty() {
        let mut tags = blended.requested_tags.clone();
        if tags.is_empty() {
            tags.push(blended.target_vibe.key().to_string());
        }
        let tag_candidates = fetch_tag_search_candidates(&tags, config.playlist_size);
        let mut seen_ids: HashSet<String> = candidates
            .iter()
            .map(|candidate| candidate.metadata.id.clone())
            .collect();
        for item in tag_candidates {
            if seen_ids.insert(item.metadata.id.clone()) {
                candidates.push(item);
            }
        }
    }

    if candidates.is_empty() {
        return candidates;
    }

    if config.engine_mode == EngineMode::AudioMl {
        enrich_audio_ml_features(&mut candidates);
    }

    candidates
}

/// Fetches recordings matching the requested mood/genre tags from MusicBrainz.
/// Cached for 7 days so repeated Smart Playlist or cold-start runs are instant.
fn fetch_tag_search_candidates(tags: &[String], limit: usize) -> Vec<CandidateTrack> {
    if tags.is_empty() {
        return Vec::new();
    }
    let normalized: Vec<String> = tags
        .iter()
        .map(|tag| tag.trim().to_ascii_lowercase())
        .filter(|tag| !tag.is_empty())
        .collect();
    if normalized.is_empty() {
        return Vec::new();
    }
    let cache_key = format!("mb_tag::{}::{limit}", normalized.join("+"));
    if let Some(cached) = read_cache_bytes(&cache_key) {
        return parse_musicbrainz_tag_search(&cached, &normalized);
    }
    let url = build_musicbrainz_tag_search_url(&normalized, limit);
    let requests = [build_get_request(url)];
    let settled = execute_batch(&requests);
    let Some(bytes) = settled.into_iter().next().flatten() else {
        return Vec::new();
    };
    write_cache_bytes(&cache_key, &bytes);
    parse_musicbrainz_tag_search(&bytes, &normalized)
}

fn select_diverse_seeds(blended: &BlendedTaste) -> Vec<TrackMetadata> {
    let mut seeds = Vec::new();
    let mut seen_ids = HashSet::new();
    for cluster in &blended.clusters {
        for track in cluster.seed_tracks.iter().take(2) {
            if seeds.len() < MAX_SEED_TRACKS && seen_ids.insert(track.id.clone()) {
                seeds.push(track.clone());
            }
        }
    }
    seeds
}

fn lookup_seed_mbids(seed_tracks: &[TrackMetadata]) -> (Vec<String>, Vec<String>) {
    let mut recording_mbids = Vec::new();
    let mut artist_mbids = Vec::new();
    let mut uncached_requests = Vec::new();
    let mut uncached_cache_keys = Vec::new();

    for track in seed_tracks {
        if let Some(mbid) = &track.recording_mbid {
            recording_mbids.push(mbid.clone());
        }
        if let Some(mbid) = &track.artist_mbid {
            artist_mbids.push(mbid.clone());
        }
        let artist_name = track.artists.first().map(String::as_str).unwrap_or("");
        if artist_name.is_empty() || track.title.is_empty() {
            continue;
        }
        let cache_key = format!(
            "lb_lookup::{}::{}",
            artist_name.to_ascii_lowercase(),
            track.title.to_ascii_lowercase()
        );
        if let Some(cached_bytes) = read_cache_bytes(&cache_key) {
            if let Some(lookup) = parse_lb_lookup(&cached_bytes) {
                collect_lookup_mbids(lookup, &mut recording_mbids, &mut artist_mbids);
            }
        } else {
            let url = build_lb_lookup_url(artist_name, &track.title);
            uncached_requests.push(build_get_request(url));
            uncached_cache_keys.push(cache_key);
        }
    }

    if !uncached_requests.is_empty() {
        let settled = execute_batch(&uncached_requests);
        for (cache_key, maybe_bytes) in uncached_cache_keys.into_iter().zip(settled.into_iter()) {
            if let Some(bytes) = maybe_bytes {
                write_cache_bytes(&cache_key, &bytes);
                if let Some(lookup) = parse_lb_lookup(&bytes) {
                    collect_lookup_mbids(lookup, &mut recording_mbids, &mut artist_mbids);
                }
            }
        }
    }

    dedup_strings(&mut recording_mbids);
    dedup_strings(&mut artist_mbids);
    (recording_mbids, artist_mbids)
}

fn fetch_graph_candidates(
    seed_recording_mbids: &[String],
    seed_artist_mbids: &[String],
) -> Vec<CandidateTrack> {
    let mut requests = Vec::new();
    let mut kinds = Vec::new();

    if !seed_recording_mbids.is_empty() {
        let url = build_lb_similar_recordings_url(seed_recording_mbids);
        requests.push(build_get_request(url));
        kinds.push("recordings");
    }
    if !seed_artist_mbids.is_empty() {
        let url = build_lb_similar_artists_url(seed_artist_mbids);
        requests.push(build_get_request(url));
        kinds.push("artists");
    }

    let settled = execute_batch(&requests);
    let mut candidates = Vec::new();
    let mut similar_artists = Vec::new();

    for (kind, maybe_bytes) in kinds.into_iter().zip(settled.into_iter()) {
        let Some(bytes) = maybe_bytes else {
            continue;
        };
        if kind == "recordings" {
            for rec in parse_lb_similar_recordings(&bytes) {
                candidates.push(CandidateTrack {
                    metadata: TrackMetadata {
                        id: format!("taste_explorer:mbid:{}", rec.recording_mbid),
                        title: rec.recording_name,
                        artists: vec![rec.artist_name],
                        album: None,
                        genres: Vec::new(),
                        tags: Vec::new(),
                        year: None,
                        duration_secs: None,
                        language: None,
                        recording_mbid: Some(rec.recording_mbid),
                        artist_mbid: None,
                        acoustic: None,
                        collaborative_score: rec.score,
                        is_local: false,
                        local_path: None,
                        cover_url: None,
                    },
                    source: CandidateSource::ListenBrainzSimilarRecording,
                    collaborative_score: rec.score,
                });
            }
        } else if kind == "artists" {
            similar_artists = parse_lb_similar_artists(&bytes);
        }
    }

    similar_artists.truncate(MAX_SIMILAR_ARTISTS);
    if !similar_artists.is_empty() {
        let top_requests: Vec<HttpRequest> = similar_artists
            .iter()
            .map(|artist| {
                build_get_request(build_lb_artist_top_recordings_url(&artist.artist_mbid))
            })
            .collect();
        let top_results = execute_batch(&top_requests);
        for (artist, maybe_bytes) in similar_artists.into_iter().zip(top_results.into_iter()) {
            if let Some(bytes) = maybe_bytes {
                let tracks = parse_lb_artist_top_recordings(
                    &bytes,
                    &artist.artist_name,
                    &artist.artist_mbid,
                    artist.score,
                );
                candidates.extend(tracks);
            }
        }
    }

    candidates
}

fn enrich_audio_ml_features(candidates: &mut [CandidateTrack]) {
    let mut acoustic_requests = Vec::new();
    let mut acoustic_indices = Vec::new();
    let mut acoustic_keys = Vec::new();

    for (index, candidate) in candidates.iter_mut().enumerate() {
        let Some(mbid) = candidate.metadata.recording_mbid.clone() else {
            continue;
        };
        let acoustic_key = format!("ab_highlevel::{mbid}");
        if let Some(cached) = read_cache_bytes(&acoustic_key) {
            candidate.metadata.acoustic = parse_acousticbrainz_highlevel(&cached);
        } else if acoustic_requests.len() < MAX_ACOUSTIC_FETCHES {
            acoustic_requests.push(build_get_request(build_acousticbrainz_highlevel_url(&mbid)));
            acoustic_indices.push(index);
            acoustic_keys.push(acoustic_key);
        }

        let mb_key = format!("mb_rec::{mbid}");
        if let Some(cached) = read_cache_bytes(&mb_key) {
            if let Some(enrichment) = parse_musicbrainz_recording(&cached) {
                candidate.metadata.tags.extend(enrichment.tags);
                if candidate.metadata.language.is_none() {
                    candidate.metadata.language = enrichment.language;
                }
                if candidate.metadata.year.is_none() {
                    candidate.metadata.year = enrichment.year;
                }
                if candidate.metadata.album.is_none() {
                    candidate.metadata.album = enrichment.album;
                }
            }
        }
    }

    if !acoustic_requests.is_empty() {
        let responses = execute_batch(&acoustic_requests);
        for ((index, cache_key), maybe_bytes) in acoustic_indices
            .into_iter()
            .zip(acoustic_keys.into_iter())
            .zip(responses.into_iter())
        {
            if let Some(bytes) = maybe_bytes {
                write_cache_bytes(&cache_key, &bytes);
                candidates[index].metadata.acoustic = parse_acousticbrainz_highlevel(&bytes);
            }
        }
    }

    // Fetch MusicBrainz metadata for up to 6 candidates that still lack
    // language/tags.
    let mut mb_requests = Vec::new();
    let mut mb_indices = Vec::new();
    let mut mb_keys = Vec::new();
    for (index, candidate) in candidates.iter().enumerate() {
        if candidate.metadata.tags.is_empty() && mb_requests.len() < 6 {
            if let Some(mbid) = &candidate.metadata.recording_mbid {
                let cache_key = format!("mb_rec::{mbid}");
                if read_cache_bytes(&cache_key).is_none() {
                    mb_requests.push(build_get_request(build_musicbrainz_recording_url(mbid)));
                    mb_indices.push(index);
                    mb_keys.push(cache_key);
                }
            }
        }
    }

    if !mb_requests.is_empty() {
        let responses = execute_batch(&mb_requests);
        for ((index, cache_key), maybe_bytes) in mb_indices
            .into_iter()
            .zip(mb_keys.into_iter())
            .zip(responses.into_iter())
        {
            if let Some(bytes) = maybe_bytes {
                write_cache_bytes(&cache_key, &bytes);
                if let Some(enrichment) = parse_musicbrainz_recording(&bytes) {
                    let meta = &mut candidates[index].metadata;
                    meta.tags.extend(enrichment.tags);
                    if meta.language.is_none() {
                        meta.language = enrichment.language;
                    }
                    if meta.year.is_none() {
                        meta.year = enrichment.year;
                    }
                    if meta.album.is_none() {
                        meta.album = enrichment.album;
                    }
                }
            }
        }
    }
}

fn collect_lookup_mbids(
    lookup: ListenBrainzLookup,
    recording_mbids: &mut Vec<String>,
    artist_mbids: &mut Vec<String>,
) {
    if let Some(recording_mbid) = lookup.recording_mbid {
        recording_mbids.push(recording_mbid);
    }
    artist_mbids.extend(lookup.artist_mbids);
}

fn dedup_strings(values: &mut Vec<String>) {
    let mut seen = HashSet::new();
    values.retain(|value| seen.insert(value.clone()));
}

fn build_get_request(url: String) -> HttpRequest {
    let mut headers = HashMap::new();
    headers.insert("User-Agent".to_string(), USER_AGENT.to_string());
    HttpRequest::get(url)
        .headers(headers)
        .timeout_ms(HTTP_TIMEOUT_MS)
}

fn execute_batch(requests: &[HttpRequest]) -> Vec<Option<Vec<u8>>> {
    match batch_request_settled(requests) {
        Ok(results) => results
            .into_iter()
            .map(|result| match result {
                Ok(response) if response.is_success() => Some(response.body),
                Ok(response) => {
                    warn!("HTTP request returned status {}", response.status_code);
                    None
                }
                Err(error) => {
                    warn!("HTTP request failed: {:?}", error);
                    None
                }
            })
            .collect(),
        Err(error) => {
            warn!("Batch HTTP request failed: {:?}", error);
            vec![None; requests.len()]
        }
    }
}

fn read_cache_bytes(key: &str) -> Option<Vec<u8>> {
    match host_get_cache(GetCacheRequest {
        key: key.to_string(),
    }) {
        Ok(response) => response.data.filter(|bytes| !bytes.is_empty()),
        Err(error) => {
            warn!("Cache read failed for '{}': {:?}", key, error);
            None
        }
    }
}

fn write_cache_bytes(key: &str, data: &[u8]) {
    if let Err(error) = host_set_cache(SetCacheRequest {
        key: key.to_string(),
        data: data.to_vec(),
        ttl_seconds: Some(CACHE_TTL_SECS),
    }) {
        warn!("Cache write failed for '{}': {:?}", key, error);
    }
}
