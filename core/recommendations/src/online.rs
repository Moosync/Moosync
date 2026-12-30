use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
    time::{Duration, Instant},
};

use futures::{StreamExt, future::join_all};
use songs_proto::moosync::types::{Genre, Song};
use taste_explorer_engine::{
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
    ranker::{CandidateSource, CandidateTrack},
};
use tracing::Instrument;

const USER_AGENT: &str = "Moosync-Recommendations/1.0 (https://moosync.app)";
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
const CACHE_TTL: Duration = Duration::from_secs(6 * 3_600);
const MAX_SEED_TRACKS: usize = 6;
const MAX_SIMILAR_ARTISTS: usize = 6;
const MAX_ACOUSTIC_FETCHES: usize = 12;
const MAX_METADATA_ENRICH_CONCURRENCY: usize = 6;
const ITUNES_SEARCH_URL: &str = "https://itunes.apple.com/search";

pub struct OnlineDiscoveryClient {
    http: reqwest::Client,
    cache: Mutex<HashMap<String, (Instant, Vec<u8>)>>,
}

impl Default for OnlineDiscoveryClient {
    #[tracing::instrument(level = "debug", skip_all)]
    fn default() -> Self { Self::new() }
}

impl OnlineDiscoveryClient {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(HTTP_TIMEOUT)
            .build()
            .unwrap_or_default();
        Self {
            http,
            cache: Mutex::new(HashMap::new()),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_cached(&self, cache_key: &str, url: String) -> Option<Vec<u8>> {
        {
            let guard = self.cache.lock().unwrap();
            if let Some((stored_at, bytes)) = guard.get(cache_key)
                && stored_at.elapsed() < CACHE_TTL
            {
                return Some(bytes.clone());
            }
        }
        let response = match self.http.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => resp,
            Ok(resp) => {
                tracing::debug!("Discovery request to {} returned {}", url, resp.status());
                return None;
            }
            Err(error) => {
                tracing::debug!("Discovery request failed for {}: {:?}", url, error);
                return None;
            }
        };
        let bytes = response.bytes().await.ok()?.to_vec();
        self.cache
            .lock()
            .unwrap()
            .insert(cache_key.to_string(), (Instant::now(), bytes.clone()));
        Some(bytes)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn fetch_online_candidates(
        &self,
        blended: &BlendedTaste,
        config: &TasteConfig,
    ) -> Vec<CandidateTrack> {
        if !config.online_discovery {
            return Vec::new();
        }

        let seed_tracks = select_diverse_seeds(blended);
        let mut candidates = Vec::new();
        if !seed_tracks.is_empty() {
            let (seed_recording_mbids, seed_artist_mbids) =
                self.lookup_seed_mbids(&seed_tracks).await;
            if !seed_recording_mbids.is_empty() || !seed_artist_mbids.is_empty() {
                candidates.extend(
                    self.fetch_graph_candidates(&seed_recording_mbids, &seed_artist_mbids)
                        .await,
                );
            }
        }

        if !blended.requested_tags.is_empty() || candidates.is_empty() {
            let mut tags = blended.requested_tags.clone();
            if tags.is_empty() {
                tags.push(blended.target_vibe.key().to_string());
            }
            let tag_candidates = self
                .fetch_tag_search_candidates(&tags, config.playlist_size)
                .await;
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
            self.enrich_audio_ml_features(&mut candidates).await;
        }

        candidates
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_tag_search_candidates(
        &self,
        tags: &[String],
        limit: usize,
    ) -> Vec<CandidateTrack> {
        let normalized: Vec<String> = tags
            .iter()
            .map(|tag| tag.trim().to_ascii_lowercase())
            .filter(|tag| !tag.is_empty())
            .collect();
        if normalized.is_empty() {
            return Vec::new();
        }
        let cache_key = format!("mb_tag::{}::{limit}", normalized.join("+"));
        let url = build_musicbrainz_tag_search_url(&normalized, limit);
        let Some(bytes) = self.fetch_cached(&cache_key, url).await else {
            return Vec::new();
        };
        parse_musicbrainz_tag_search(&bytes, &normalized)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn lookup_seed_mbids(&self, seed_tracks: &[TrackMetadata]) -> (Vec<String>, Vec<String>) {
        let mut recording_mbids = Vec::new();
        let mut artist_mbids = Vec::new();
        let mut pending = Vec::new();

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
            let url = build_lb_lookup_url(artist_name, &track.title);
            pending.push((cache_key, url));
        }

        let responses =
            join_all(pending.into_iter().map(|(key, url)| {
                async move { self.fetch_cached(&key, url).await }.in_current_span()
            }))
            .await;

        for bytes in responses.into_iter().flatten() {
            if let Some(lookup) = parse_lb_lookup(&bytes) {
                collect_lookup_mbids(lookup, &mut recording_mbids, &mut artist_mbids);
            }
        }

        dedup_strings(&mut recording_mbids);
        dedup_strings(&mut artist_mbids);
        (recording_mbids, artist_mbids)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_graph_candidates(
        &self,
        seed_recording_mbids: &[String],
        seed_artist_mbids: &[String],
    ) -> Vec<CandidateTrack> {
        let rec_future = async {
            if seed_recording_mbids.is_empty() {
                return Vec::new();
            }
            let key = format!("lb_sim_rec::{}", seed_recording_mbids.join(","));
            let url = build_lb_similar_recordings_url(seed_recording_mbids);
            let Some(bytes) = self.fetch_cached(&key, url).await else {
                return Vec::new();
            };
            parse_lb_similar_recordings(&bytes)
                .into_iter()
                .map(|rec| CandidateTrack {
                    metadata: TrackMetadata {
                        id: format!("moosync_rec:mbid:{}", rec.recording_mbid),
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
                })
                .collect::<Vec<_>>()
        }
        .in_current_span();

        let artist_future = async {
            if seed_artist_mbids.is_empty() {
                return Vec::new();
            }
            let key = format!("lb_sim_art::{}", seed_artist_mbids.join(","));
            let url = build_lb_similar_artists_url(seed_artist_mbids);
            let Some(bytes) = self.fetch_cached(&key, url).await else {
                return Vec::new();
            };
            parse_lb_similar_artists(&bytes)
        }
        .in_current_span();

        let (rec_candidates, similar_artists) = futures::join!(rec_future, artist_future);
        let mut candidates = rec_candidates;

        let top_futures = similar_artists
            .into_iter()
            .take(MAX_SIMILAR_ARTISTS)
            .map(|artist| {
                async move {
                    let key = format!("lb_art_top::{}", artist.artist_mbid);
                    let url = build_lb_artist_top_recordings_url(&artist.artist_mbid);
                    let Some(bytes) = self.fetch_cached(&key, url).await else {
                        return Vec::new();
                    };
                    parse_lb_artist_top_recordings(
                        &bytes,
                        &artist.artist_name,
                        &artist.artist_mbid,
                        artist.score,
                    )
                }
                .in_current_span()
            });

        for batch in join_all(top_futures).await {
            candidates.extend(batch);
        }

        let mut seen = HashSet::new();
        candidates.retain(|candidate| {
            let key = format!(
                "{}::{}",
                candidate.metadata.title.to_ascii_lowercase(),
                candidate
                    .metadata
                    .artists
                    .first()
                    .map(|artist| artist.to_ascii_lowercase())
                    .unwrap_or_default()
            );
            seen.insert(key)
        });
        candidates
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn enrich_audio_ml_features(&self, candidates: &mut [CandidateTrack]) {
        let targets: Vec<(usize, String)> = candidates
            .iter()
            .enumerate()
            .filter_map(|(index, candidate)| {
                candidate
                    .metadata
                    .recording_mbid
                    .as_ref()
                    .map(|mbid| (index, mbid.clone()))
            })
            .take(MAX_ACOUSTIC_FETCHES)
            .collect();

        let futures = targets.iter().map(|(index, mbid)| {
            let idx = *index;
            let mbid = mbid.clone();
            async move {
                let ab_key = format!("ab_hl::{mbid}");
                let ab_url = build_acousticbrainz_highlevel_url(&mbid);
                let mb_key = format!("mb_rec::{mbid}");
                let mb_url = build_musicbrainz_recording_url(&mbid);
                let (ab_bytes, mb_bytes) = futures::join!(
                    self.fetch_cached(&ab_key, ab_url),
                    self.fetch_cached(&mb_key, mb_url)
                );
                (idx, ab_bytes, mb_bytes)
            }
            .in_current_span()
        });

        for (index, ab_bytes, mb_bytes) in join_all(futures).await {
            if let Some(bytes) = ab_bytes
                && let Some(features) = parse_acousticbrainz_highlevel(&bytes)
            {
                candidates[index].metadata.acoustic = Some(features);
            }
            if let Some(bytes) = mb_bytes
                && let Some(info) = parse_musicbrainz_recording(&bytes)
            {
                if candidates[index].metadata.language.is_none() {
                    candidates[index].metadata.language = info.language;
                }
                if candidates[index].metadata.year.is_none() {
                    candidates[index].metadata.year = info.year;
                }
                if !info.tags.is_empty() {
                    candidates[index].metadata.tags.extend(info.tags);
                }
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn enrich_songs_metadata(&self, songs: &mut [Song]) {
        for song in songs.iter_mut() {
            backfill_song_entity_covers(song);
        }

        let mut artists_to_lookup: Vec<String> = Vec::new();
        let mut seen_artists: HashSet<String> = HashSet::new();
        for song in songs.iter() {
            if !song.genre.is_empty() {
                continue;
            }
            let Some(artist_name) = song
                .artists
                .iter()
                .find_map(|artist| artist.artist_name.as_deref())
                .map(str::trim)
                .filter(|name| !name.is_empty())
            else {
                continue;
            };
            let key = artist_name.to_ascii_lowercase();
            if seen_artists.insert(key) {
                artists_to_lookup.push(artist_name.to_string());
            }
        }

        let artist_genres: HashMap<String, String> = futures::stream::iter(artists_to_lookup)
            .map(|artist| {
                async move {
                    let genre = self.lookup_itunes_genre(&artist, "musicArtist").await;
                    (artist.to_ascii_lowercase(), genre)
                }
                .in_current_span()
            })
            .buffer_unordered(MAX_METADATA_ENRICH_CONCURRENCY)
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .filter_map(|(artist_key, genre)| genre.map(|value| (artist_key, value)))
            .collect();

        let mut fallback_queries: Vec<(usize, String)> = Vec::new();
        for (index, song) in songs.iter_mut().enumerate() {
            if !song.genre.is_empty() {
                continue;
            }
            let primary_artist = song
                .artists
                .iter()
                .find_map(|artist| artist.artist_name.as_deref())
                .map(str::trim)
                .filter(|name| !name.is_empty());
            if let Some(artist_name) = primary_artist
                && let Some(genre_name) = artist_genres.get(&artist_name.to_ascii_lowercase())
            {
                song.genre.push(Genre {
                    genre_name: Some(genre_name.clone()),
                    ..Default::default()
                });
                continue;
            }
            let title = song
                .song
                .as_ref()
                .and_then(|inner| inner.title.as_deref())
                .map(str::trim)
                .unwrap_or("");
            if !title.is_empty() {
                let query = match primary_artist {
                    Some(artist_name) => format!("{artist_name} {title}"),
                    None => title.to_string(),
                };
                fallback_queries.push((index, query));
            }
        }

        if !fallback_queries.is_empty() {
            let song_genres: Vec<(usize, Option<String>)> = futures::stream::iter(fallback_queries)
                .map(|(index, query)| {
                    async move {
                        let genre = self.lookup_itunes_genre(&query, "song").await;
                        (index, genre)
                    }
                    .in_current_span()
                })
                .buffer_unordered(MAX_METADATA_ENRICH_CONCURRENCY)
                .collect()
                .await;
            for (index, genre) in song_genres {
                if let Some(genre_name) = genre {
                    songs[index].genre.push(Genre {
                        genre_name: Some(genre_name),
                        ..Default::default()
                    });
                }
            }
        }

        for song in songs.iter_mut() {
            if !song.genre.is_empty() {
                continue;
            }
            let metadata = crate::service::song_to_metadata(song);
            let language = metadata.resolved_language();
            if let Some(genre_name) = language_to_fallback_genre(&language) {
                song.genre.push(Genre {
                    genre_name: Some(genre_name.to_string()),
                    ..Default::default()
                });
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn lookup_itunes_genre(&self, term: &str, entity: &str) -> Option<String> {
        let trimmed = term.trim();
        if trimmed.is_empty() {
            return None;
        }
        let cache_key = format!("itunes_genre::{entity}::{}", trimmed.to_ascii_lowercase());
        let encoded_term = url_encode_component(trimmed);
        let url =
            format!("{ITUNES_SEARCH_URL}?term={encoded_term}&media=music&entity={entity}&limit=1");
        let bytes = self.fetch_cached(&cache_key, url).await?;
        parse_itunes_primary_genre(&bytes)
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn backfill_song_entity_covers(song: &mut Song) {
    let cover = song.song.as_ref().and_then(|inner| {
        inner
            .song_cover_path_high
            .clone()
            .filter(|path| !path.trim().is_empty())
            .or_else(|| {
                inner
                    .song_cover_path_low
                    .clone()
                    .filter(|path| !path.trim().is_empty())
            })
    });
    let Some(cover_url) = cover else {
        return;
    };
    if let Some(inner) = song.song.as_mut() {
        if inner
            .song_cover_path_high
            .as_deref()
            .is_none_or(|path| path.trim().is_empty())
        {
            inner.song_cover_path_high = Some(cover_url.clone());
        }
        if inner
            .song_cover_path_low
            .as_deref()
            .is_none_or(|path| path.trim().is_empty())
        {
            inner.song_cover_path_low = Some(cover_url.clone());
        }
    }
    if let Some(album) = song.album.as_mut() {
        if album
            .album_coverpath_high
            .as_deref()
            .is_none_or(|path| path.trim().is_empty())
        {
            album.album_coverpath_high = Some(cover_url.clone());
        }
        if album
            .album_coverpath_low
            .as_deref()
            .is_none_or(|path| path.trim().is_empty())
        {
            album.album_coverpath_low = Some(cover_url.clone());
        }
    }
    for artist in &mut song.artists {
        if artist
            .artist_coverpath
            .as_deref()
            .is_none_or(|path| path.trim().is_empty())
        {
            artist.artist_coverpath = Some(cover_url.clone());
        }
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn parse_itunes_primary_genre(bytes: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let genre = value
        .pointer("/results/0/primaryGenreName")
        .and_then(serde_json::Value::as_str)?
        .trim();
    if genre.is_empty() || genre.eq_ignore_ascii_case("music") {
        return None;
    }
    Some(genre.to_string())
}

#[tracing::instrument(level = "trace", skip_all)]
fn language_to_fallback_genre(language: &str) -> Option<&'static str> {
    match language.to_ascii_lowercase().as_str() {
        "pa" | "punjabi" => Some("Punjabi"),
        "hi" | "hindi" => Some("Hindi"),
        "ko" | "korean" => Some("K-Pop"),
        "es" | "spanish" => Some("Latin"),
        "ja" | "japanese" => Some("J-Pop"),
        "fr" | "french" => Some("French Pop"),
        "ta" | "tamil" => Some("Tamil"),
        "te" | "telugu" => Some("Telugu"),
        _ => None,
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn url_encode_component(input: &str) -> String {
    let mut encoded = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            b' ' => encoded.push('+'),
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
}

#[tracing::instrument(level = "debug", skip_all)]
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

#[tracing::instrument(level = "debug", skip_all)]
fn collect_lookup_mbids(
    lookup: ListenBrainzLookup,
    recording_mbids: &mut Vec<String>,
    artist_mbids: &mut Vec<String>,
) {
    if let Some(mbid) = lookup.recording_mbid {
        recording_mbids.push(mbid);
    }
    artist_mbids.extend(lookup.artist_mbids);
}

#[tracing::instrument(level = "debug", skip_all)]
fn dedup_strings(values: &mut Vec<String>) {
    let mut seen = HashSet::new();
    values.retain(|value| !value.is_empty() && seen.insert(value.clone()));
}
