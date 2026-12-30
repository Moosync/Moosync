#![no_main]
//! Taste Explorer — open-source ML music recommendation extension for Moosync.
//!
//! Features:
//! - **Option 1 (Audio + Acoustic ML)** and **Option 3 (Metadata-Lite)** modes
//!   with a live toggle in Settings → Extensions.
//! - Multiple contextual taste profiles (time of day, day of week, vibe,
//!   language, mixed languages, and skip feedback).
//! - K-Means++ clustering + MMR diversity balancing to populate autoplay
//!   queues, dynamic Taste Mix playlists, and saved playlists from the context
//!   menu.
//! - Strictly **on-the-fly**: zero background daemons or off-app activity.

mod engine;
mod host_bridge;
mod playlists;
mod preferences_ui;

use std::sync::Mutex;

use engine::{
    clustering::{BlendOverride, ProfileBlender},
    config::{TasteConfig, parse_genre_list, parse_preferred_languages, parse_vibe_preference},
    context::EnergyVibe,
    features::TrackMetadata,
    profiles::{ListeningEvent, PlaybackOrigin, TasteProfileStore},
    ranker::{CandidateSource, CandidateTrack, rank_and_select},
};
use moosync_edk::{
    MoosyncResult,
    api::{
        Accounts, ContextMenu, DatabaseEvents, Extension, PlayerEvents, PlayerProvider,
        PreferenceEvents, Provider, add_playlist, add_to_playlist, register_extension,
        register_user_preference,
    },
    handler::MoosyncError,
    info,
    types::{
        AddPlaylistRequest, AddToPlaylistRequest, ContextMenuActionRequest,
        ContextMenuActionResponse, ContextMenuReturnType, CustomRequest, CustomRequestResponse,
        Playlist, PreferenceChangedRequest, RegisterUserPreferenceRequest,
        RequestedPlaylistContextMenuRequest, RequestedPlaylistContextMenuResponse,
        RequestedPlaylistSongsRequest, RequestedPlaylistSongsResponse, RequestedPlaylistsRequest,
        RequestedPlaylistsResponse, RequestedRecommendationsRequest,
        RequestedRecommendationsResponse, RequestedSongContextMenuRequest,
        RequestedSongContextMenuResponse, Song, SongChangedRequest,
    },
    warn,
};

const ACTION_BUILD_FROM_SONGS: &str = "taste_build_from_songs";
const ACTION_EXPAND_PLAYLIST: &str = "taste_expand_playlist";
const REQUEST_CREATE_SMART_PLAYLIST: &str = "create_smart_playlist";
const COLD_START_HISTORY_THRESHOLD: usize = 3;
const MAX_SESSION_SONGS: usize = 20;

#[derive(Default)]
struct SessionState {
    cached_config: Option<TasteConfig>,
    recent_session_tracks: Vec<TrackMetadata>,
    context_menu_songs: Vec<TrackMetadata>,
    context_menu_playlist_name: Option<String>,
}

struct TasteExplorerExtension {
    state: Mutex<SessionState>,
}

impl TasteExplorerExtension {
    fn new() -> Self {
        Self {
            state: Mutex::new(SessionState::default()),
        }
    }

    fn current_config(&self) -> TasteConfig {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(config) = &guard.cached_config {
            return config.clone();
        }
        let loaded = preferences_ui::load_config_from_host();
        guard.cached_config = Some(loaded.clone());
        loaded
    }

    fn refresh_config(&self) {
        let loaded = preferences_ui::load_config_from_host();
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.cached_config = Some(loaded);
    }

    fn session_seed_tracks(&self) -> Vec<TrackMetadata> {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.recent_session_tracks.clone()
    }

    /// Runs the full recommendation pipeline on the fly for a single request.
    fn generate_recommendations(
        &self,
        explicit_override: Option<BlendOverride>,
        extra_seed_songs: &[Song],
    ) -> Vec<Song> {
        let config = self.current_config();
        let now_secs = host_bridge::current_timestamp_secs();
        let mut listening_history = host_bridge::load_listening_history();
        for favorite_track in host_bridge::load_favorite_songs() {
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
        let library_tracks = host_bridge::load_library_songs();

        let store = TasteProfileStore::build_from_history(
            &listening_history,
            &library_tracks,
            &config,
            now_secs,
        );

        let mut merged_override = explicit_override.unwrap_or_default();
        for song in extra_seed_songs {
            merged_override
                .seed_tracks
                .push(host_bridge::song_to_metadata(song));
        }
        if merged_override.seed_tracks.is_empty() {
            merged_override.seed_tracks = self.session_seed_tracks();
        }

        // Insufficient taste profile fallback: when there are fewer than 3
        // listens, fall back to mood + preferred languages + preferred genres +
        // up to 2 library songs as seeds so fresh installs still get relevant
        // mixes.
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
            info!(
                "Taste Explorer cold-start fallback active (history={}, seeds={}, tags={:?})",
                listening_history.len(),
                merged_override.seed_tracks.len(),
                merged_override.forced_tags
            );
        }

        let blended =
            ProfileBlender::blend_and_cluster(&store, &config, now_secs, Some(merged_override));

        let mut candidates = host_bridge::fetch_online_candidates(&blended, &config);
        for track in library_tracks {
            candidates.push(CandidateTrack {
                metadata: track,
                source: CandidateSource::LocalLibrary,
                collaborative_score: 0.45,
            });
        }

        let ranked = rank_and_select(
            candidates,
            &blended,
            &store,
            config.engine_mode,
            config.playlist_size,
        );

        let cluster_summary: Vec<String> = blended
            .clusters
            .iter()
            .map(|cluster| {
                format!(
                    "#{}({}/{}/{:.0}%)",
                    cluster.cluster_id + 1,
                    cluster.dominant_vibe.label(),
                    cluster.dominant_language,
                    cluster.weight * 100.0
                )
            })
            .collect();
        info!(
            "Taste Explorer generated {} tracks (mode={:?}, clusters=[{}], profiles={:?})",
            ranked.len(),
            config.engine_mode,
            cluster_summary.join(", "),
            blended.active_profile_ids
        );
        for item in ranked.iter().take(3) {
            info!(
                "  pick '{}' (cluster={}, score={:.3}): {}",
                item.metadata.title,
                item.assigned_cluster + 1,
                item.final_score,
                item.reason
            );
        }

        ranked
            .into_iter()
            .map(|item| host_bridge::metadata_to_song(&item.metadata))
            .collect()
    }
}

impl Extension for TasteExplorerExtension {}
impl Accounts for TasteExplorerExtension {}
impl DatabaseEvents for TasteExplorerExtension {}
impl PlayerProvider for TasteExplorerExtension {}

impl Provider for TasteExplorerExtension {
    fn requested_recommendations(
        &self,
        req: RequestedRecommendationsRequest,
    ) -> MoosyncResult<RequestedRecommendationsResponse> {
        let songs = self.generate_recommendations(None, &req.related_songs);
        Ok(RequestedRecommendationsResponse { songs })
    }

    fn requested_playlists(
        &self,
        _req: RequestedPlaylistsRequest,
    ) -> MoosyncResult<RequestedPlaylistsResponse> {
        let config = self.current_config();
        let now_secs = host_bridge::current_timestamp_secs();
        let sample_covers = host_bridge::collect_sample_cover_urls(6);
        let playlists = playlists::build_playlist_list(&config, now_secs, &sample_covers);
        Ok(RequestedPlaylistsResponse { playlists })
    }

    fn requested_playlist_songs(
        &self,
        req: RequestedPlaylistSongsRequest,
    ) -> MoosyncResult<RequestedPlaylistSongsResponse> {
        let Some(blend_override) = playlists::resolve_blend_override(&req.id) else {
            return Err(MoosyncError::String(format!(
                "Unknown Taste Explorer playlist id: {}",
                req.id
            )));
        };
        let songs = self.generate_recommendations(Some(blend_override), &[]);
        Ok(RequestedPlaylistSongsResponse {
            songs,
            next_page_token: None,
        })
    }

    fn custom_request(&self, req: CustomRequest) -> MoosyncResult<CustomRequestResponse> {
        if req.request_id != REQUEST_CREATE_SMART_PLAYLIST {
            return Ok(CustomRequestResponse {
                mime_type: None,
                data: None,
                redirect_url: None,
            });
        }

        let payload = req.payload.as_ref();
        let read_string = |key: &str| -> String {
            payload
                .and_then(|s| s.fields.get(key))
                .and_then(|val| match &val.kind {
                    Some(moosync_edk::types::value::Kind::StringValue(text)) => {
                        Some(text.trim().to_string())
                    }
                    _ => None,
                })
                .unwrap_or_default()
        };

        let raw_name = read_string("name");
        let raw_mood = read_string("mood");
        let raw_languages = read_string("languages");
        let raw_genres = read_string("genres");
        let raw_seed_songs = read_string("seed_songs");

        let vibe = match parse_vibe_preference(&raw_mood) {
            engine::config::VibePreference::Upbeat => Some(EnergyVibe::Upbeat),
            engine::config::VibePreference::Balanced => Some(EnergyVibe::Balanced),
            engine::config::VibePreference::Lowkey => Some(EnergyVibe::Lowkey),
            engine::config::VibePreference::Focus => Some(EnergyVibe::Focus),
            engine::config::VibePreference::Auto => None,
        };
        let languages = parse_preferred_languages(&raw_languages);
        let forced_tags = parse_genre_list(&raw_genres);
        let library_tracks = host_bridge::load_library_songs();
        let seed_tracks = parse_seed_songs(&raw_seed_songs, &library_tracks);

        let playlist_name = if !raw_name.is_empty() {
            raw_name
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

        let songs = self.generate_recommendations(Some(override_cfg), &[]);
        let cover_path = songs.iter().find_map(|song| {
            song.song.as_ref().and_then(|inner| {
                inner
                    .song_cover_path_high
                    .clone()
                    .or_else(|| inner.song_cover_path_low.clone())
            })
        });
        let track_count = songs.len();

        let created = add_playlist(AddPlaylistRequest {
            playlist: Some(Playlist {
                playlist_name: playlist_name.clone(),
                playlist_desc: Some("Created with Taste Explorer Smart Mix.".to_string()),
                playlist_coverpath: cover_path,
                ..Default::default()
            }),
        })?;
        if !songs.is_empty() {
            add_to_playlist(AddToPlaylistRequest {
                playlist_id: created.playlist_id,
                songs,
            })?;
        }

        let escaped_name = playlist_name.replace('\\', "\\\\").replace('"', "\\\"");
        let response_json = format!(
            "{{\"created\":true,\"playlist_name\":\"{escaped_name}\",\"track_count\":{track_count}}}"
        );
        Ok(CustomRequestResponse {
            mime_type: Some("application/json".to_string()),
            data: Some(response_json.into_bytes()),
            redirect_url: None,
        })
    }
}

/// Parses comma- or newline-separated seed entries (`"Title - Artist"` or
/// `"Title"`), matching local library songs first and synthesizing lookup seeds
/// for anything not yet in the library.
fn parse_seed_songs(raw_input: &str, library_tracks: &[TrackMetadata]) -> Vec<TrackMetadata> {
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

impl ContextMenu for TasteExplorerExtension {
    fn requested_song_context_menu(
        &self,
        req: RequestedSongContextMenuRequest,
    ) -> MoosyncResult<RequestedSongContextMenuResponse> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.context_menu_songs = req
            .songs
            .iter()
            .map(host_bridge::song_to_metadata)
            .collect();
        Ok(RequestedSongContextMenuResponse {
            menu: Some(ContextMenuReturnType {
                action_id: ACTION_BUILD_FROM_SONGS.to_string(),
                name: "Build Taste Cluster Playlist".to_string(),
                icon: String::new(),
            }),
        })
    }

    fn requested_playlist_context_menu(
        &self,
        req: RequestedPlaylistContextMenuRequest,
    ) -> MoosyncResult<RequestedPlaylistContextMenuResponse> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.context_menu_playlist_name = req.playlist.map(|playlist| playlist.playlist_name);
        Ok(RequestedPlaylistContextMenuResponse {
            menu: Some(ContextMenuReturnType {
                action_id: ACTION_EXPAND_PLAYLIST.to_string(),
                name: "Generate Matching Taste Mix".to_string(),
                icon: String::new(),
            }),
        })
    }

    fn context_menu_action(
        &self,
        req: ContextMenuActionRequest,
    ) -> MoosyncResult<ContextMenuActionResponse> {
        let (seed_tracks, playlist_name) = {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if req.action_id == ACTION_BUILD_FROM_SONGS {
                let first_title = guard
                    .context_menu_songs
                    .first()
                    .map(|track| track.title.clone())
                    .unwrap_or_else(|| "Selection".to_string());
                (
                    guard.context_menu_songs.clone(),
                    format!("Taste Cluster · {first_title}"),
                )
            } else if req.action_id == ACTION_EXPAND_PLAYLIST {
                let base_name = guard
                    .context_menu_playlist_name
                    .clone()
                    .unwrap_or_else(|| "Library".to_string());
                (Vec::new(), format!("Taste Mix · {base_name}"))
            } else {
                return Ok(ContextMenuActionResponse {});
            }
        };

        let override_cfg = BlendOverride {
            seed_tracks,
            ..BlendOverride::default()
        };
        let songs = self.generate_recommendations(Some(override_cfg), &[]);
        let created = add_playlist(AddPlaylistRequest {
            playlist: Some(Playlist {
                playlist_name: playlist_name.clone(),
                playlist_desc: Some("Generated on-the-fly by Taste Explorer ML.".to_string()),
                ..Default::default()
            }),
        })?;
        if !songs.is_empty() {
            add_to_playlist(AddToPlaylistRequest {
                playlist_id: created.playlist_id,
                songs,
            })?;
        }
        info!("Taste Explorer created playlist '{playlist_name}'");
        Ok(ContextMenuActionResponse {})
    }
}

impl PlayerEvents for TasteExplorerExtension {
    /// Lightweight O(1) in-memory session log — NO ML or network work happens
    /// here.
    fn song_changed(&self, req: SongChangedRequest) -> MoosyncResult<()> {
        let Some(song) = req.song else {
            return Ok(());
        };
        let metadata = host_bridge::song_to_metadata(&song);
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.recent_session_tracks.push(metadata);
        if guard.recent_session_tracks.len() > MAX_SESSION_SONGS {
            guard.recent_session_tracks.remove(0);
        }
        Ok(())
    }
}

impl PreferenceEvents for TasteExplorerExtension {
    fn preference_changed(&self, _req: PreferenceChangedRequest) -> MoosyncResult<()> {
        self.refresh_config();
        Ok(())
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn init() {
    if let Err(error) = register_extension(Box::new(TasteExplorerExtension::new())) {
        warn!("Failed to register Taste Explorer extension: {:?}", error);
        return;
    }
    let prefs = preferences_ui::build_preference_items();
    if let Err(error) = register_user_preference(RegisterUserPreferenceRequest { prefs }) {
        warn!("Failed to register Taste Explorer preferences: {:?}", error);
    }
}
