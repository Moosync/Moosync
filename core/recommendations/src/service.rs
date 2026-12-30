use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use database::Database;
use preferences::{
    keys::{
        PreferenceItemExt, RECOMMENDATION_ENGINE_MODE, RECOMMENDATION_EXPLORATION_RATIO,
        RECOMMENDATION_LANGUAGE_MODE, RECOMMENDATION_ONLINE_DISCOVERY,
        RECOMMENDATION_PREFERRED_GENRES, RECOMMENDATION_PREFERRED_LANGUAGES, RECOMMENDATION_VIBE,
    },
    preferences::PreferenceConfig,
};
use songs_proto::moosync::types::{
    Album, AnalyticsQueryOptions, AnalyticsSortBy, Artist, Genre, GetSongOptions, InnerSong,
    PlaybackSource, Playlist, Song, SongType,
};
use taste_explorer_engine::{
    clustering::{BlendOverride, ProfileBlender},
    config::{
        EngineMode, LanguageMode, TasteConfig, VibePreference, parse_engine_mode, parse_genre_list,
        parse_language_mode, parse_preferred_languages, parse_vibe_preference,
    },
    context::EnergyVibe,
    features::TrackMetadata,
    profiles::{ListeningEvent, PlaybackOrigin, TasteProfileStore},
    ranker::{CandidateSource, CandidateTrack, rank_and_select},
};
use types::prelude::core_to_proto_duration;

use crate::{online::OnlineDiscoveryClient, playlists};

const COLD_START_HISTORY_THRESHOLD: usize = 3;
const MAX_SESSION_SONGS: usize = 20;
const MAX_HISTORY_ENTRIES: usize = 250;
const MAX_LIBRARY_CANDIDATES: usize = 500;
const MAX_PLAYLIST_TASTE_SONGS: usize = 300;
const RECOMMENDATIONS_CACHE_TTL: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone)]
pub struct SmartPlaylistInput {
    pub name: String,
    pub mood: String,
    pub languages: String,
    pub genres: String,
    pub seed_songs: String,
    pub seed_song_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SmartPlaylistResult {
    pub playlist_id: String,
    pub playlist_name: String,
    pub track_count: usize,
}

pub struct RecommendationService {
    online: OnlineDiscoveryClient,
    recent_session_tracks: Mutex<Vec<TrackMetadata>>,
    recommendations_cache: Mutex<HashMap<String, (Instant, Vec<Song>)>>,
}

impl Default for RecommendationService {
    #[tracing::instrument(level = "debug", skip_all)]
    fn default() -> Self { Self::new() }
}

impl RecommendationService {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self {
        Self {
            online: OnlineDiscoveryClient::new(),
            recent_session_tracks: Mutex::new(Vec::new()),
            recommendations_cache: Mutex::new(HashMap::new()),
        }
    }

    /// Logs the currently playing track into the lightweight in-memory session
    /// seed buffer.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn record_session_song(&self, song: &Song) {
        let metadata = song_to_metadata(song);
        let mut guard = self.recent_session_tracks.lock().unwrap();
        guard.push(metadata);
        if guard.len() > MAX_SESSION_SONGS {
            guard.remove(0);
        }
    }

    /// Clears cached recommendations so subsequent requests re-score against
    /// fresh preferences, skips, or library changes.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn invalidate_cache(&self) { self.recommendations_cache.lock().unwrap().clear(); }

    /// Backfills missing album/artist covers and populates missing genres
    /// using online metadata lookup with lightweight language fallbacks.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn enrich_songs_metadata(&self, songs: &mut [Song]) {
        self.online.enrich_songs_metadata(songs).await;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn load_config(prefs: &PreferenceConfig) -> TasteConfig {
        let engine_mode = prefs
            .load(&RECOMMENDATION_ENGINE_MODE)
            .value::<String>()
            .map(|raw| parse_engine_mode(raw == "metadata_lite"))
            .unwrap_or(EngineMode::AudioMl);
        let exploration_ratio = prefs
            .load(&RECOMMENDATION_EXPLORATION_RATIO)
            .value::<f32>()
            .map(|pct| (pct / 100.0).clamp(0.0, 1.0))
            .unwrap_or(0.45);
        let vibe_preference = prefs
            .load(&RECOMMENDATION_VIBE)
            .value::<String>()
            .map(|raw| parse_vibe_preference(&raw))
            .unwrap_or(VibePreference::Auto);
        let language_mode = prefs
            .load(&RECOMMENDATION_LANGUAGE_MODE)
            .value::<String>()
            .map(|raw| parse_language_mode(&raw))
            .unwrap_or(LanguageMode::Auto);
        let preferred_languages = prefs
            .load(&RECOMMENDATION_PREFERRED_LANGUAGES)
            .value::<String>()
            .map(|raw| parse_preferred_languages(&raw))
            .unwrap_or_default();
        let preferred_genres = prefs
            .load(&RECOMMENDATION_PREFERRED_GENRES)
            .value::<String>()
            .map(|raw| parse_genre_list(&raw))
            .unwrap_or_default();
        let online_discovery = prefs
            .load(&RECOMMENDATION_ONLINE_DISCOVERY)
            .value::<bool>()
            .unwrap_or(true);

        TasteConfig {
            engine_mode,
            exploration_ratio,
            vibe_preference,
            language_mode,
            preferred_languages,
            preferred_genres,
            online_discovery,
            timezone_offset_minutes: local_timezone_offset_minutes(),
            ..TasteConfig::default()
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_taste_mix_playlists(&self, prefs: &PreferenceConfig) -> Vec<Playlist> {
        let config = Self::load_config(prefs);
        playlists::build_playlist_list(&config, current_unix_seconds())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_taste_mix_songs(
        &self,
        db: &Database,
        prefs: &PreferenceConfig,
        playlist_id: &str,
    ) -> Vec<Song> {
        let Some(blend_override) = playlists::resolve_blend_override(playlist_id) else {
            return Vec::new();
        };
        let cache_key = format!("mix::{playlist_id}");
        if let Some(cached) = self.read_cached_songs(&cache_key) {
            return cached;
        }
        let songs = self
            .generate_recommendations(db, prefs, Some(blend_override), &[])
            .await;
        if !songs.is_empty() {
            self.write_cached_songs(cache_key, songs.clone());
        }
        songs
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_explore_recommendations(
        &self,
        db: &Database,
        prefs: &PreferenceConfig,
    ) -> Vec<Song> {
        const CACHE_KEY: &str = "explore::default";
        if let Some(cached) = self.read_cached_songs(CACHE_KEY) {
            return cached;
        }
        let songs = self.generate_recommendations(db, prefs, None, &[]).await;
        if !songs.is_empty() {
            self.write_cached_songs(CACHE_KEY.to_string(), songs.clone());
        }
        songs
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn generate_song_radio(
        &self,
        db: &Database,
        prefs: &PreferenceConfig,
        seed_song: &Song,
    ) -> Vec<Song> {
        let override_cfg = BlendOverride {
            seed_tracks: vec![song_to_metadata(seed_song)],
            seed_dominance: Some(0.80),
            exploration_ratio: Some(0.55),
            ..BlendOverride::default()
        };
        self.generate_recommendations_excluding(
            db,
            prefs,
            Some(override_cfg),
            &[],
            std::slice::from_ref(seed_song),
        )
        .await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn generate_queue_autoplay(
        &self,
        db: &Database,
        prefs: &PreferenceConfig,
        queue_songs: &[Song],
    ) -> Vec<Song> {
        if queue_songs.is_empty() {
            return self.generate_recommendations(db, prefs, None, &[]).await;
        }
        if queue_songs.len() == 1 {
            return self.generate_song_radio(db, prefs, &queue_songs[0]).await;
        }
        let mut seen_ids = HashSet::new();
        let mut seed_tracks = Vec::new();
        for song in queue_songs.iter().rev() {
            let meta = song_to_metadata(song);
            if seen_ids.insert(meta.id.clone()) {
                seed_tracks.push(meta);
            }
        }
        let override_cfg = BlendOverride {
            seed_tracks,
            seed_dominance: Some(0.80),
            exploration_ratio: Some(0.50),
            ..BlendOverride::default()
        };
        self.generate_recommendations_excluding(db, prefs, Some(override_cfg), &[], queue_songs)
            .await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn generate_recommendations(
        &self,
        db: &Database,
        prefs: &PreferenceConfig,
        explicit_override: Option<BlendOverride>,
        extra_seed_songs: &[Song],
    ) -> Vec<Song> {
        self.generate_recommendations_excluding(db, prefs, explicit_override, extra_seed_songs, &[])
            .await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn generate_recommendations_excluding(
        &self,
        db: &Database,
        prefs: &PreferenceConfig,
        explicit_override: Option<BlendOverride>,
        extra_seed_songs: &[Song],
        excluded_songs: &[Song],
    ) -> Vec<Song> {
        let config = Self::load_config(prefs);
        let now_secs = current_unix_seconds();
        let mut listening_history = load_listening_history(db).await;
        let mut seen_positive_ids = HashSet::new();
        for favorite_track in load_favorite_songs(db).await {
            seen_positive_ids.insert(favorite_track.id.clone());
            listening_history.push(ListeningEvent {
                track: favorite_track,
                started_at_secs: now_secs,
                listened_secs: 200.0,
                completed: true,
                skipped: false,
                replayed: false,
                origin: PlaybackOrigin::Manual,
            });
        }
        for playlist_track in load_saved_playlist_songs(db).await {
            if !seen_positive_ids.insert(playlist_track.id.clone()) {
                continue;
            }
            listening_history.push(ListeningEvent {
                track: playlist_track,
                started_at_secs: now_secs,
                listened_secs: 180.0,
                completed: true,
                skipped: false,
                replayed: false,
                origin: PlaybackOrigin::Manual,
            });
        }
        let library_tracks = load_library_songs(db).await;

        let store = TasteProfileStore::build_from_history(
            &listening_history,
            &library_tracks,
            &config,
            now_secs,
        );

        let mut merged_override = explicit_override.unwrap_or_default();
        for song in extra_seed_songs {
            merged_override.seed_tracks.push(song_to_metadata(song));
        }
        if merged_override.seed_tracks.is_empty() {
            merged_override.seed_tracks = self.recent_session_tracks.lock().unwrap().clone();
        }
        if merged_override.seed_dominance.is_some() && !merged_override.seed_tracks.is_empty() {
            self.hydrate_seed_tracks(&mut merged_override.seed_tracks, &library_tracks)
                .await;
        }

        if listening_history.len() < COLD_START_HISTORY_THRESHOLD {
            if merged_override.forced_tags.is_empty() {
                if !config.preferred_genres.is_empty() {
                    merged_override.forced_tags = config.preferred_genres.clone();
                } else if let Some(vibe) = merged_override.vibe {
                    merged_override.forced_tags = vec![vibe.key().to_string()];
                }
            }
            if merged_override.preferred_languages.is_none()
                && !config.preferred_languages.is_empty()
            {
                merged_override.preferred_languages = Some(config.preferred_languages.clone());
            }
            if merged_override.seed_tracks.is_empty() {
                merged_override.seed_tracks = library_tracks.iter().take(2).cloned().collect();
            }
        }

        let blended =
            ProfileBlender::blend_and_cluster(&store, &config, now_secs, Some(merged_override));

        let mut candidates = self.online.fetch_online_candidates(&blended, &config).await;
        for track in library_tracks {
            candidates.push(CandidateTrack {
                metadata: track,
                source: CandidateSource::LocalLibrary,
                collaborative_score: 0.45,
            });
        }
        if !excluded_songs.is_empty() {
            candidates = filter_out_candidate_tracks(candidates, excluded_songs);
        }

        let ranked = rank_and_select(
            candidates,
            &blended,
            &store,
            config.engine_mode,
            config.playlist_size,
        );

        let songs: Vec<Song> = ranked
            .into_iter()
            .map(|item| metadata_to_song(&item.metadata))
            .collect();
        if excluded_songs.is_empty() {
            songs
        } else {
            filter_out_songs(songs, excluded_songs)
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn hydrate_seed_tracks(
        &self,
        seeds: &mut [TrackMetadata],
        library_tracks: &[TrackMetadata],
    ) {
        let mut missing_indices = Vec::new();
        let mut songs_to_enrich = Vec::new();

        for (index, seed) in seeds.iter_mut().enumerate() {
            if !seed.genres.is_empty() {
                continue;
            }
            let title_key = seed.title.trim().to_ascii_lowercase();
            let artist_key = seed.primary_artist_key();
            if let Some(matched) = library_tracks.iter().find(|track| {
                track.id == seed.id
                    || (!title_key.is_empty()
                        && track.title.trim().to_ascii_lowercase() == title_key
                        && (artist_key.is_empty() || track.primary_artist_key() == artist_key))
            }) {
                if !matched.genres.is_empty() {
                    seed.genres = matched.genres.clone();
                }
                if seed.tags.is_empty() && !matched.tags.is_empty() {
                    seed.tags = matched.tags.clone();
                }
                if seed.language.is_none() {
                    seed.language = matched.language.clone();
                }
                if seed.year.is_none() {
                    seed.year = matched.year;
                }
            }
            if seed.genres.is_empty() {
                missing_indices.push(index);
                songs_to_enrich.push(metadata_to_song(seed));
            }
        }

        if songs_to_enrich.is_empty() {
            return;
        }
        self.online
            .enrich_songs_metadata(&mut songs_to_enrich)
            .await;
        for (index, enriched) in missing_indices.into_iter().zip(songs_to_enrich.into_iter()) {
            let genres: Vec<String> = enriched
                .genre
                .into_iter()
                .filter_map(|genre| genre.genre_name)
                .filter(|name| !name.trim().is_empty())
                .collect();
            if !genres.is_empty() {
                seeds[index].genres = genres;
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn create_smart_playlist(
        &self,
        db: &Database,
        prefs: &PreferenceConfig,
        input: SmartPlaylistInput,
    ) -> Result<SmartPlaylistResult, String> {
        let vibe = match parse_vibe_preference(&input.mood) {
            VibePreference::Upbeat => Some(EnergyVibe::Upbeat),
            VibePreference::Balanced => Some(EnergyVibe::Balanced),
            VibePreference::Lowkey => Some(EnergyVibe::Lowkey),
            VibePreference::Focus => Some(EnergyVibe::Focus),
            VibePreference::Auto => None,
        };
        let languages = parse_preferred_languages(&input.languages);
        let forced_tags = parse_genre_list(&input.genres);
        let library_tracks = load_library_songs(db).await;
        let mut seed_tracks = Vec::new();
        let mut seen_seed_ids = HashSet::new();
        for seed_id in &input.seed_song_ids {
            if let Some(matched) = library_tracks.iter().find(|track| track.id == *seed_id)
                && seen_seed_ids.insert(matched.id.clone())
            {
                seed_tracks.push(matched.clone());
            }
        }
        if !input.seed_songs.trim().is_empty() {
            for parsed in parse_seed_songs(&input.seed_songs, &library_tracks) {
                if seen_seed_ids.insert(parsed.id.clone()) {
                    seed_tracks.push(parsed);
                }
            }
        }

        let raw_name = input.name.trim();
        let playlist_name = if !raw_name.is_empty() {
            raw_name.to_string()
        } else if !forced_tags.is_empty() {
            format!("Smart Mix · {}", forced_tags[0])
        } else if let Some(selected_vibe) = vibe {
            format!("Smart Mix · {}", selected_vibe.label())
        } else if let Some(first_seed) = seed_tracks.first() {
            format!("Smart Mix · {}", first_seed.title)
        } else {
            "Smart Mix".to_string()
        };

        let override_cfg = BlendOverride {
            vibe,
            preferred_languages: (!languages.is_empty()).then_some(languages),
            forced_tags,
            exploration_ratio: Some(0.65),
            seed_tracks,
            ..BlendOverride::default()
        };

        let mut songs = self
            .generate_recommendations(db, prefs, Some(override_cfg), &[])
            .await;
        if !songs.is_empty() {
            self.enrich_songs_metadata(&mut songs).await;
        }
        let cover_path = songs.iter().find_map(|song| {
            song.song.as_ref().and_then(|inner| {
                inner
                    .song_cover_path_high
                    .clone()
                    .or_else(|| inner.song_cover_path_low.clone())
            })
        });
        let track_count = songs.len();

        let playlist = Playlist {
            playlist_name: playlist_name.clone(),
            playlist_desc: Some("Created with Moosync Taste Explorer ML.".to_string()),
            playlist_coverpath: cover_path,
            ..Default::default()
        };
        let playlist_id = db
            .create_playlist(playlist)
            .await
            .map_err(|error| error.to_string())?;
        if !songs.is_empty() {
            db.add_to_playlist(&playlist_id, &songs)
                .await
                .map_err(|error| error.to_string())?;
        }
        self.invalidate_cache();

        Ok(SmartPlaylistResult {
            playlist_id,
            playlist_name,
            track_count,
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn build_cluster_playlist_from_songs(
        &self,
        db: &Database,
        prefs: &PreferenceConfig,
        songs: &[Song],
        title: String,
    ) -> Result<String, String> {
        let override_cfg = BlendOverride {
            seed_tracks: songs.iter().map(song_to_metadata).collect(),
            ..BlendOverride::default()
        };
        let mut generated = self
            .generate_recommendations(db, prefs, Some(override_cfg), &[])
            .await;
        if !generated.is_empty() {
            self.enrich_songs_metadata(&mut generated).await;
        }
        let playlist = Playlist {
            playlist_name: title,
            playlist_desc: Some("Generated on-the-fly by Moosync Taste Explorer ML.".to_string()),
            ..Default::default()
        };
        let playlist_id = db
            .create_playlist(playlist)
            .await
            .map_err(|error| error.to_string())?;
        if !generated.is_empty() {
            db.add_to_playlist(&playlist_id, &generated)
                .await
                .map_err(|error| error.to_string())?;
        }
        self.invalidate_cache();
        Ok(playlist_id)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn read_cached_songs(&self, key: &str) -> Option<Vec<Song>> {
        let guard = self.recommendations_cache.lock().unwrap();
        let (stored_at, songs) = guard.get(key)?;
        (stored_at.elapsed() < RECOMMENDATIONS_CACHE_TTL).then(|| songs.clone())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn write_cached_songs(&self, key: String, songs: Vec<Song>) {
        self.recommendations_cache
            .lock()
            .unwrap()
            .insert(key, (Instant::now(), songs));
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn filter_out_candidate_tracks(
    candidates: Vec<CandidateTrack>,
    excluded: &[Song],
) -> Vec<CandidateTrack> {
    let mut excluded_ids = HashSet::new();
    let mut excluded_keys = HashSet::new();
    for song in excluded {
        if let Some(id) = song
            .song
            .as_ref()
            .and_then(|inner| inner.id.as_deref())
            .filter(|value| !value.trim().is_empty())
        {
            excluded_ids.insert(id.to_string());
        }
        if let Some(title) = song
            .song
            .as_ref()
            .and_then(|inner| inner.title.as_deref())
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| !value.is_empty())
        {
            let artist = song
                .artists
                .first()
                .and_then(|a| a.artist_name.as_deref())
                .map(|value| value.trim().to_ascii_lowercase())
                .unwrap_or_default();
            excluded_keys.insert(format!("{title}::{artist}"));
        }
    }

    candidates
        .into_iter()
        .filter(|candidate| {
            if !candidate.metadata.id.trim().is_empty()
                && excluded_ids.contains(&candidate.metadata.id)
            {
                return false;
            }
            let title = candidate.metadata.title.trim().to_ascii_lowercase();
            let artist = candidate
                .metadata
                .artists
                .first()
                .map(|value| value.trim().to_ascii_lowercase())
                .unwrap_or_default();
            if !title.is_empty() && excluded_keys.contains(&format!("{title}::{artist}")) {
                return false;
            }
            true
        })
        .collect()
}

#[tracing::instrument(level = "debug", skip_all)]
fn filter_out_songs(candidates: Vec<Song>, excluded: &[Song]) -> Vec<Song> {
    let mut excluded_ids = HashSet::new();
    let mut excluded_keys = HashSet::new();
    for song in excluded {
        if let Some(id) = song
            .song
            .as_ref()
            .and_then(|inner| inner.id.as_deref())
            .filter(|value| !value.trim().is_empty())
        {
            excluded_ids.insert(id.to_string());
        }
        if let Some(title) = song
            .song
            .as_ref()
            .and_then(|inner| inner.title.as_deref())
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| !value.is_empty())
        {
            let artist = song
                .artists
                .first()
                .and_then(|a| a.artist_name.as_deref())
                .map(|value| value.trim().to_ascii_lowercase())
                .unwrap_or_default();
            excluded_keys.insert(format!("{title}::{artist}"));
        }
    }

    candidates
        .into_iter()
        .filter(|candidate| {
            if let Some(id) = candidate
                .song
                .as_ref()
                .and_then(|inner| inner.id.as_deref())
                .filter(|value| !value.trim().is_empty())
                && excluded_ids.contains(id)
            {
                return false;
            }
            if let Some(title) = candidate
                .song
                .as_ref()
                .and_then(|inner| inner.title.as_deref())
                .map(|value| value.trim().to_ascii_lowercase())
                .filter(|value| !value.is_empty())
            {
                let artist = candidate
                    .artists
                    .first()
                    .and_then(|a| a.artist_name.as_deref())
                    .map(|value| value.trim().to_ascii_lowercase())
                    .unwrap_or_default();
                if excluded_keys.contains(&format!("{title}::{artist}")) {
                    return false;
                }
            }
            true
        })
        .collect()
}

#[tracing::instrument(level = "debug", skip_all)]
async fn load_listening_history(db: &Database) -> Vec<ListeningEvent> {
    let mut events = Vec::new();
    let mut page_token: Option<String> = None;

    while events.len() < MAX_HISTORY_ENTRIES {
        let options = AnalyticsQueryOptions {
            limit: Some(100),
            page_token: page_token.clone(),
            sort_by: Some(AnalyticsSortBy::LastPlayed as i32),
            ..Default::default()
        };
        let Ok(response) = db.get_listening_history(options).await else {
            break;
        };
        for entry in response.entries {
            let origin = match entry.source() {
                PlaybackSource::Autoplay => PlaybackOrigin::Autoplay,
                PlaybackSource::Unknown => PlaybackOrigin::Unknown,
                _ => PlaybackOrigin::Manual,
            };
            let Some(song) = entry.song else {
                continue;
            };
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
                replayed: entry.replayed,
                origin,
            });
        }
        page_token = response.next_page_token;
        if page_token.is_none() {
            break;
        }
    }

    events.truncate(MAX_HISTORY_ENTRIES);
    events
}

#[tracing::instrument(level = "debug", skip_all)]
async fn load_favorite_songs(db: &Database) -> Vec<TrackMetadata> {
    let options = GetSongOptions {
        playlist: Some(Playlist {
            playlist_id: Some("favorites".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    db.get_songs_by_options(options)
        .await
        .unwrap_or_default()
        .iter()
        .map(song_to_metadata)
        .collect()
}

#[tracing::instrument(level = "debug", skip_all)]
async fn load_saved_playlist_songs(db: &Database) -> Vec<TrackMetadata> {
    let saved_playlists = db
        .get_playlists(Playlist::default(), false)
        .await
        .unwrap_or_default();
    let mut tracks = Vec::new();
    let mut seen_ids = HashSet::new();

    for playlist in saved_playlists {
        if playlist
            .extension
            .as_deref()
            .is_some_and(|ext| !ext.is_empty())
        {
            continue;
        }
        let Some(playlist_id) = playlist.playlist_id.as_deref() else {
            continue;
        };
        if playlist_id == "favorites" || playlists::is_taste_mix_playlist_id(Some(playlist_id)) {
            continue;
        }
        let songs = db.get_playlist_songs(playlist_id).await.unwrap_or_default();
        for song in songs {
            let metadata = song_to_metadata(&song);
            if seen_ids.insert(metadata.id.clone()) {
                tracks.push(metadata);
                if tracks.len() >= MAX_PLAYLIST_TASTE_SONGS {
                    return tracks;
                }
            }
        }
    }

    tracks
}

#[tracing::instrument(level = "debug", skip_all)]
async fn load_library_songs(db: &Database) -> Vec<TrackMetadata> {
    db.get_songs_by_options(GetSongOptions::default())
        .await
        .unwrap_or_default()
        .iter()
        .take(MAX_LIBRARY_CANDIDATES)
        .map(song_to_metadata)
        .collect()
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn parse_seed_songs(raw_input: &str, library_tracks: &[TrackMetadata]) -> Vec<TrackMetadata> {
    let mut seeds = Vec::new();
    for entry in raw_input.split([',', '\n']) {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lowered = trimmed.to_ascii_lowercase();
        if let Some(matched) = library_tracks.iter().find(|track| {
            track.title.to_ascii_lowercase().contains(&lowered)
                || lowered.contains(&track.title.to_ascii_lowercase())
        }) {
            seeds.push(matched.clone());
            continue;
        }
        let (title, artist) = if let Some((left, right)) = trimmed.split_once(" - ") {
            (left.trim().to_string(), right.trim().to_string())
        } else {
            (trimmed.to_string(), String::new())
        };
        seeds.push(TrackMetadata {
            id: format!("seed::{lowered}"),
            title,
            artists: if artist.is_empty() {
                Vec::new()
            } else {
                vec![artist]
            },
            album: None,
            genres: Vec::new(),
            tags: Vec::new(),
            year: None,
            duration_secs: None,
            language: None,
            recording_mbid: None,
            artist_mbid: None,
            acoustic: None,
            collaborative_score: 0.9,
            is_local: false,
            local_path: None,
            cover_url: None,
        });
    }
    seeds
}

#[tracing::instrument(level = "debug", skip_all)]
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

#[tracing::instrument(level = "debug", skip_all)]
pub fn metadata_to_song(track: &TrackMetadata) -> Song {
    let duration = track
        .duration_secs
        .map(|seconds| core_to_proto_duration(Duration::from_secs_f64(seconds.max(0.0))));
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
            song_cover_path_low: track.cover_url.clone(),
            extension: None,
            playback_url: None,
            ..Default::default()
        }),
        album: track.album.as_ref().map(|album_name| Album {
            album_name: Some(album_name.clone()),
            album_artist: track.artists.first().cloned(),
            album_coverpath_high: track.cover_url.clone(),
            album_coverpath_low: track.cover_url.clone(),
            ..Default::default()
        }),
        artists: track
            .artists
            .iter()
            .enumerate()
            .map(|(index, artist_name)| Artist {
                artist_name: Some(artist_name.clone()),
                artist_coverpath: track.cover_url.clone(),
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

#[tracing::instrument(level = "trace", skip_all)]
fn current_unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(1_704_535_200)
}

#[cfg(unix)]
#[tracing::instrument(level = "trace", skip_all)]
fn local_timezone_offset_minutes() -> i32 {
    #[repr(C)]
    struct CTm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
        tm_gmtoff: isize,
        tm_zone: *const u8,
    }

    unsafe extern "C" {
        fn time(t: *mut i64) -> i64;
        fn localtime_r(timep: *const i64, result: *mut CTm) -> *mut CTm;
    }

    let mut now = 0_i64;
    let mut local = CTm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null(),
    };
    unsafe {
        time(&mut now);
        if localtime_r(&now, &mut local).is_null() {
            return 0;
        }
    }
    ((local.tm_gmtoff / 60) as i32).clamp(-720, 840)
}

#[cfg(windows)]
#[tracing::instrument(level = "trace", skip_all)]
fn local_timezone_offset_minutes() -> i32 {
    #[repr(C)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }

    #[repr(C)]
    struct TimeZoneInformation {
        bias: i32,
        standard_name: [u16; 32],
        standard_date: SystemTime,
        standard_bias: i32,
        daylight_name: [u16; 32],
        daylight_date: SystemTime,
        daylight_bias: i32,
    }

    unsafe extern "system" {
        fn GetTimeZoneInformation(lp_time_zone_information: *mut TimeZoneInformation) -> u32;
    }

    let mut info = unsafe { std::mem::zeroed::<TimeZoneInformation>() };
    let zone_id = unsafe { GetTimeZoneInformation(&mut info) };
    let extra_bias = match zone_id {
        1 => info.standard_bias,
        2 => info.daylight_bias,
        _ => 0,
    };
    (-(info.bias + extra_bias)).clamp(-720, 840)
}

#[cfg(not(any(unix, windows)))]
#[tracing::instrument(level = "trace", skip_all)]
fn local_timezone_offset_minutes() -> i32 { 0 }
