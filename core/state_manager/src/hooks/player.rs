use std::{
    collections::{HashMap, HashSet},
    error::Error,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use cache::{CacheCategory, CacheManager};
use extensions::ExtensionGroupExt;
use extensions_proto::moosync::types::{
    ExtensionProviderScope, PlaybackDetailsRequestedRequest, PlaybackDetailsRequestedResponse,
    PlayerState, PlayerStateChangedRequest, QueueState, RequestedRecommendationsRequest,
    SeekedRequest, SongChangedRequest, SongQueueChangedRequest, VolumeChangedRequest,
    player_event::Event as ProtoPlayerEvent,
};
use futures::StreamExt;
use player::{
    AutoplayResolver, DiskAudioCacheContext, FallbackResolution, NoopAudioCacheContext,
    PlayerHandler, SourceResolver, error::PlayerError,
};
use preferences::keys::{
    AUTOPLAY_WEIGHT, CACHE_MAX_SIZE_AUDIO_MB, CACHE_MAX_SIZE_BLURRED_COVER_MB,
    CACHE_MAX_SIZE_EXTENSION_DISK_MB, CACHE_MAX_SIZE_IMAGE_MB, CACHE_MAX_SIZE_LOGS_MB,
    CACHE_MAX_SIZE_THUMBNAILS_MB, CACHE_MAX_SIZE_WASMTIME_MB, CLEAR_QUEUE, CROSSFADE_DURATION,
    DISABLE_AUDIO_CACHE, DISABLE_AUTOPLAY, GAPLESS_PLAYBACK, NORMALIZATION_LEVEL,
    NormalizationLevel, PERSIST_PLAYBACK_STATE, PreferenceItemExt, RECOMMENDATION_ENGINE_MODE,
    RECOMMENDATION_EXPLORATION_RATIO, RECOMMENDATION_LANGUAGE_MODE,
    RECOMMENDATION_ONLINE_DISCOVERY, RECOMMENDATION_PREFERRED_GENRES,
    RECOMMENDATION_PREFERRED_LANGUAGES, RECOMMENDATION_VIBE, VOLUME_NORMALIZATION,
};
use songs_proto::moosync::types::{Song, SongType};
use tracing::{Instrument, error, warn};
use types::player::{AudioPlayerContext, PlaybackAudioConfig};

use super::Hook;
use crate::StateManager;

const YOUTUBE_EXTENSION_ID: &str = "app.moosync.youtube.js";
const YOUTUBE_SEARCH_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

static YOUTUBE_SEARCH_CACHE: LazyLock<Mutex<HashMap<String, String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn is_valid_youtube_video_id(value: &str) -> bool {
    value.len() == 11
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn extract_youtube_video_id_from_html(html: &str) -> Option<String> {
    for marker in [r#""videoRenderer":{"videoId":""#, r#""videoId":""#] {
        let mut rest = html;
        while let Some(pos) = rest.find(marker) {
            let after = &rest[pos + marker.len()..];
            if let Some(end) = after.find('"') {
                let candidate = &after[..end];
                if is_valid_youtube_video_id(candidate) {
                    return Some(candidate.to_string());
                }
            }
            rest = after;
        }
    }
    None
}

#[tracing::instrument(level = "trace", skip_all)]
fn song_has_youtube_id(song: &Song) -> bool {
    let Some(inner) = song.song.as_ref() else {
        return false;
    };
    if inner.r#type == SongType::Spotify as i32 {
        return false;
    }
    let candidate = inner
        .id
        .as_deref()
        .or(inner.url.as_deref())
        .unwrap_or_default()
        .trim();
    is_valid_youtube_video_id(candidate)
        || candidate.contains("youtube.com")
        || candidate.contains("youtu.be")
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn build_youtube_lookup_song(song: &Song, video_id: &str) -> Song {
    let mut cloned = song.clone();
    let inner = cloned.song.get_or_insert_with(Default::default);
    inner.id = Some(video_id.to_string());
    inner.url = Some(format!("https://www.youtube.com/watch?v={video_id}"));
    inner.extension = None;
    inner.r#type = SongType::Url as i32;
    cloned
}

#[tracing::instrument(level = "debug", skip_all)]
async fn search_youtube_video_id(song: &Song) -> Option<String> {
    let title = song
        .song
        .as_ref()
        .and_then(|inner| inner.title.as_deref())
        .map(str::trim)
        .unwrap_or_default();
    let artists = song
        .artists
        .iter()
        .filter_map(|artist| artist.artist_name.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let query = format!("{artists} {title}").trim().to_string();
    if query.is_empty() {
        return None;
    }
    let cache_key = query.to_ascii_lowercase();
    if let Some(cached) = YOUTUBE_SEARCH_CACHE
        .lock()
        .unwrap()
        .get(&cache_key)
        .cloned()
    {
        return Some(cached);
    }

    let mut search_url = url::Url::parse("https://www.youtube.com/results").ok()?;
    search_url
        .query_pairs_mut()
        .append_pair("search_query", &query);

    let client = reqwest::Client::builder()
        .user_agent(YOUTUBE_SEARCH_USER_AGENT)
        .timeout(Duration::from_secs(8))
        .build()
        .ok()?;
    let response = client
        .get(search_url)
        .header("Accept-Language", "en-US,en;q=0.9")
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        warn!(
            "YouTube web search returned HTTP {} for '{}'",
            response.status(),
            query
        );
        return None;
    }
    let html = response.text().await.ok()?;
    let video_id = extract_youtube_video_id_from_html(&html)?;
    YOUTUBE_SEARCH_CACHE
        .lock()
        .unwrap()
        .insert(cache_key, video_id.clone());
    Some(video_id)
}

pub struct PlayerHook;

impl Default for PlayerHook {
    #[tracing::instrument(level = "debug", skip_all)]
    fn default() -> Self { Self::new() }
}

impl PlayerHook {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self { Self }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_player_data_events(state_manager: &StateManager, player_handler: &Arc<PlayerHandler>) {
        let sm_song = state_manager.clone();
        player_handler
            .player_data
            .on_song_changed
            .listen(move |song| {
                if let Some(ref current_song) = song {
                    sm_song
                        .get_recommendation_service()
                        .record_session_song(current_song);
                }
                let sm = sm_song.clone();
                tokio::spawn(
                    async move {
                        let extensions = sm
                            .get_extension_handler()
                            .get_extensions_with_scope(ExtensionProviderScope::PlayerDataEvents)
                            .await;
                        let mut stream = extensions.with(|ext| {
                            let song = song.clone();
                            async move {
                                if let Err(err) =
                                    ext.song_changed(SongChangedRequest { song }).await
                                {
                                    error!(
                                        "Failed to notify extension {} of song_changed: {:?}",
                                        ext.get_package_name(),
                                        err
                                    );
                                }
                            }
                        });
                        while stream.next().await.is_some() {}
                    }
                    .in_current_span(),
                );
            });

        let sm_skip = state_manager.clone();
        player_handler.player_data.on_song_skipped.listen(move |_| {
            sm_skip.get_recommendation_service().invalidate_cache();
        });

        let sm_queue = state_manager.clone();
        player_handler
            .player_data
            .on_queue_updated
            .listen(move |songs| {
                let sm = sm_queue.clone();
                let index = sm.get_player_handler().player_data.get_current_idx() as u64;
                tokio::spawn(
                    async move {
                        let extensions = sm
                            .get_extension_handler()
                            .get_extensions_with_scope(ExtensionProviderScope::PlayerDataEvents)
                            .await;
                        let queue_state = Some(QueueState { songs, index });
                        let mut stream = extensions.with(|ext| {
                            let queue_state = queue_state.clone();
                            async move {
                                if let Err(err) = ext
                                    .song_queue_changed(SongQueueChangedRequest { queue_state })
                                    .await
                                {
                                    error!(
                                        "Failed to notify extension {} of song_queue_changed: {:?}",
                                        ext.get_package_name(),
                                        err
                                    );
                                }
                            }
                        });
                        while stream.next().await.is_some() {}
                    }
                    .in_current_span(),
                );
            });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_player_ui_events(state_manager: &StateManager, player_handler: &Arc<PlayerHandler>) {
        let sm_state = state_manager.clone();
        player_handler
            .player_data
            .on_player_event
            .listen(move |player_event| {
                let Some(event) = player_event.event else {
                    return;
                };
                let state = match event {
                    ProtoPlayerEvent::Play(_) => PlayerState::Playing,
                    ProtoPlayerEvent::Pause(_) => PlayerState::Paused,
                    ProtoPlayerEvent::Ended(_) => PlayerState::Ended,
                    ProtoPlayerEvent::Loading(_) => PlayerState::Loading,
                    ProtoPlayerEvent::TimeUpdate(_) | ProtoPlayerEvent::Error(_) => return,
                };
                let sm = sm_state.clone();
                tokio::spawn(
                    async move {
                        let extensions = sm
                            .get_extension_handler()
                            .get_extensions_with_scope(ExtensionProviderScope::PlayerUiEvents)
                            .await;
                        let mut stream = extensions.with(|ext| async move {
                            if let Err(err) = ext
                                .player_state_changed(PlayerStateChangedRequest {
                                    state: state as i32,
                                })
                                .await
                            {
                                error!(
                                    "Failed to notify extension {} of player_state_changed: {:?}",
                                    ext.get_package_name(),
                                    err
                                );
                            }
                        });
                        while stream.next().await.is_some() {}
                    }
                    .in_current_span(),
                );
            });

        let sm_vol = state_manager.clone();
        player_handler
            .player_data
            .on_volume_changed
            .listen(move |volume| {
                let sm = sm_vol.clone();
                tokio::spawn(
                    async move {
                        let extensions = sm
                            .get_extension_handler()
                            .get_extensions_with_scope(ExtensionProviderScope::PlayerUiEvents)
                            .await;
                        let mut stream = extensions.with(|ext| async move {
                            if let Err(err) = ext
                                .volume_changed(VolumeChangedRequest {
                                    volume: volume as f64,
                                })
                                .await
                            {
                                error!(
                                    "Failed to notify extension {} of volume_changed: {:?}",
                                    ext.get_package_name(),
                                    err
                                );
                            }
                        });
                        while stream.next().await.is_some() {}
                    }
                    .in_current_span(),
                );
            });

        let sm_seek = state_manager.clone();
        player_handler.player_data.on_seeked.listen(move |pos| {
            let sm = sm_seek.clone();
            let position = pos.as_secs_f64();
            tokio::spawn(
                async move {
                    let extensions = sm
                        .get_extension_handler()
                        .get_extensions_with_scope(ExtensionProviderScope::PlayerUiEvents)
                        .await;
                    let mut stream = extensions.with(|ext| async move {
                        if let Err(err) = ext.seeked(SeekedRequest { position }).await {
                            error!(
                                "Failed to notify extension {} of seeked: {:?}",
                                ext.get_package_name(),
                                err
                            );
                        }
                    });
                    while stream.next().await.is_some() {}
                }
                .in_current_span(),
            );
        });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_extension_players(
        state_manager: &StateManager,
        player_handler: &Arc<PlayerHandler>,
        persist_playback_state: bool,
    ) {
        let state_manager_clone = state_manager.clone();
        let player_handler_clone = Arc::clone(player_handler);
        state_manager
            .get_extension_handler()
            .on_extensions_updated
            .listen(move |_| {
                let state_manager = state_manager_clone.clone();
                let player_handler = Arc::clone(&player_handler_clone);
                tokio::spawn(
                    async move {
                        Self::sync_extension_players_once(&state_manager, &player_handler).await;
                        if player_handler.get_player_state().await == PlayerState::Stopped as i32
                            && player_handler.player_data.current_song().is_some()
                        {
                            player_handler
                                .load_initial_song(persist_playback_state)
                                .await;
                        }
                    }
                    .in_current_span(),
                );
            });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn sync_extension_players_once(
        state_manager: &StateManager,
        player_handler: &PlayerHandler,
    ) {
        let extensions = state_manager
            .get_extension_handler()
            .get_extensions_with_scope(ExtensionProviderScope::PlayerProvider)
            .await;

        let mut active_ids = HashSet::new();
        let mut stream = extensions.with(|ext| async move { ext }.in_current_span());
        while let Some(ext) = stream.next().await {
            active_ids.insert(ext.get_id().to_string());
            player_handler.add_context(ext);
        }

        for player_id in player_handler.get_player_ids() {
            if player_id.starts_with("extension:") && !active_ids.contains(&player_id) {
                player_handler.remove_context(&player_id);
            }
        }
    }
    #[tracing::instrument(level = "debug", skip_all)]
    fn apply_autoplay_preferences(state_manager: &StateManager, player_handler: &PlayerHandler) {
        let preferences = state_manager.get_preference_config();
        let disabled = preferences
            .load(&DISABLE_AUTOPLAY)
            .value::<bool>()
            .unwrap_or(false);
        player_handler.autoplay.set_enabled(!disabled);

        let weight = preferences
            .load(&AUTOPLAY_WEIGHT)
            .value::<i32>()
            .unwrap_or(50)
            .clamp(0, 100) as u8;
        player_handler.autoplay.set_weight(weight);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_autoplay_preferences(
        state_manager: &StateManager,
        player_handler: &Arc<PlayerHandler>,
    ) {
        Self::apply_autoplay_preferences(state_manager, player_handler);
        let preferences = state_manager.get_preference_config();

        let state_manager_prefs = state_manager.clone();
        let player_handler_prefs = Arc::clone(player_handler);
        preferences.on_preference_changed.listen_filtered_immediate(
            move |_| {
                Self::apply_autoplay_preferences(&state_manager_prefs, &player_handler_prefs);
            },
            vec![DISABLE_AUTOPLAY.id.clone(), AUTOPLAY_WEIGHT.id.clone()],
        );
    }
}

struct ExtensionAutoplayResolver {
    state_manager: StateManager,
}

#[async_trait]
impl AutoplayResolver for ExtensionAutoplayResolver {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_recommendations(&self, related_songs: Vec<Song>) -> Vec<Song> {
        let mut collected = self
            .state_manager
            .get_recommendation_service()
            .generate_queue_autoplay(
                &self.state_manager.get_database(),
                &self.state_manager.get_preference_config(),
                &related_songs,
            )
            .await;

        if !collected.is_empty() {
            return collected;
        }

        let extensions = self
            .state_manager
            .get_extension_handler()
            .get_extensions_with_scope(ExtensionProviderScope::Recommendations)
            .await;

        let mut stream = extensions.with(|ext| {
            let related = related_songs.clone();
            async move {
                let package_name = ext.get_package_name().to_string();
                let res = ext
                    .get_recommendations(RequestedRecommendationsRequest {
                        refresh: false,
                        related_songs: related,
                    })
                    .await;
                (package_name, res)
            }
            .in_current_span()
        });

        while let Some((package_name, res)) = stream.next().await {
            match res {
                Ok(resp) => collected.extend(resp.songs),
                Err(err) => {
                    error!(
                        "Failed to fetch autoplay recommendations from extension '{}': {:?}",
                        package_name, err
                    );
                }
            }
        }
        collected
    }
}

impl PlayerHook {
    #[tracing::instrument(level = "debug", skip_all)]
    fn apply_audio_cache_preferences(state_manager: &StateManager, player_handler: &PlayerHandler) {
        let preferences = state_manager.get_preference_config();
        let disabled = preferences
            .load(&DISABLE_AUDIO_CACHE)
            .value::<bool>()
            .unwrap_or(false);
        if disabled {
            player_handler.set_audio_cache_context(Arc::new(NoopAudioCacheContext));
        } else {
            let cache_dir = state_manager.get_cache_dir();
            player_handler.set_audio_cache_context(Arc::new(DiskAudioCacheContext::new(cache_dir)));
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn evict_caches_to_limits(state_manager: &StateManager) {
        let preferences = state_manager.get_preference_config();
        let cache_dir = state_manager.get_cache_dir();

        let limits = [
            (
                CacheCategory::AudioCache,
                preferences
                    .load(&CACHE_MAX_SIZE_AUDIO_MB)
                    .value::<u32>()
                    .unwrap_or(10240),
            ),
            (
                CacheCategory::ImageCache,
                preferences
                    .load(&CACHE_MAX_SIZE_IMAGE_MB)
                    .value::<u32>()
                    .unwrap_or(1024),
            ),
            (
                CacheCategory::BlurredCover,
                preferences
                    .load(&CACHE_MAX_SIZE_BLURRED_COVER_MB)
                    .value::<u32>()
                    .unwrap_or(512),
            ),
            (
                CacheCategory::Thumbnails,
                preferences
                    .load(&CACHE_MAX_SIZE_THUMBNAILS_MB)
                    .value::<u32>()
                    .unwrap_or(512),
            ),
            (
                CacheCategory::Wasmtime,
                preferences
                    .load(&CACHE_MAX_SIZE_WASMTIME_MB)
                    .value::<u32>()
                    .unwrap_or(512),
            ),
            (
                CacheCategory::ExtensionDisk,
                preferences
                    .load(&CACHE_MAX_SIZE_EXTENSION_DISK_MB)
                    .value::<u32>()
                    .unwrap_or(1024),
            ),
            (
                CacheCategory::Logs,
                preferences
                    .load(&CACHE_MAX_SIZE_LOGS_MB)
                    .value::<u32>()
                    .unwrap_or(256),
            ),
        ];

        tokio::spawn(
            async move {
                let manager = CacheManager::new(cache_dir);
                for (category, max_mb) in limits {
                    if max_mb == 0 {
                        continue;
                    }
                    let max_bytes = u64::from(max_mb) * 1024 * 1024;
                    if let Err(err) = manager.evict_category_to_limit(category, max_bytes).await {
                        error!("Failed to evict {:?} cache: {:?}", category, err);
                    }
                }
            }
            .in_current_span(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn apply_playback_audio_preferences(
        state_manager: &StateManager,
        player_handler: &Arc<PlayerHandler>,
    ) {
        let preferences = state_manager.get_preference_config();
        let gapless_enabled = preferences
            .load(&GAPLESS_PLAYBACK)
            .value::<bool>()
            .unwrap_or(true);
        let crossfade_ms = preferences
            .load(&CROSSFADE_DURATION)
            .value::<f32>()
            .unwrap_or(0.0)
            .clamp(0.0, 15000.0) as u64;
        let volume_normalization = preferences
            .load(&VOLUME_NORMALIZATION)
            .value::<bool>()
            .unwrap_or(false);
        let level_key = preferences
            .load(&NORMALIZATION_LEVEL)
            .value::<String>()
            .unwrap_or_else(|| "normal".to_string());
        let target_lufs = NormalizationLevel::from_key(&level_key).target_lufs();

        player_handler.set_config(PlaybackAudioConfig {
            gapless_enabled,
            crossfade_duration: Duration::from_millis(crossfade_ms),
            volume_normalization,
            target_lufs,
        });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_playback_audio_preferences(
        state_manager: &StateManager,
        player_handler: &Arc<PlayerHandler>,
    ) {
        Self::apply_playback_audio_preferences(state_manager, player_handler);
        let preferences = state_manager.get_preference_config();
        let state_manager_prefs = state_manager.clone();
        let player_handler_prefs = Arc::clone(player_handler);
        preferences.on_preference_changed.listen_filtered_immediate(
            move |_| {
                Self::apply_playback_audio_preferences(&state_manager_prefs, &player_handler_prefs);
            },
            vec![
                GAPLESS_PLAYBACK.id.clone(),
                CROSSFADE_DURATION.id.clone(),
                VOLUME_NORMALIZATION.id.clone(),
                NORMALIZATION_LEVEL.id.clone(),
            ],
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_audio_cache_preferences(
        state_manager: &StateManager,
        player_handler: &Arc<PlayerHandler>,
    ) {
        Self::apply_audio_cache_preferences(state_manager, player_handler);
        Self::evict_caches_to_limits(state_manager);

        let preferences = state_manager.get_preference_config();
        let state_manager_prefs = state_manager.clone();
        let player_handler_prefs = Arc::clone(player_handler);
        preferences.on_preference_changed.listen_filtered_immediate(
            move |_| {
                Self::apply_audio_cache_preferences(&state_manager_prefs, &player_handler_prefs);
                Self::evict_caches_to_limits(&state_manager_prefs);
            },
            vec![
                DISABLE_AUDIO_CACHE.id.clone(),
                CACHE_MAX_SIZE_AUDIO_MB.id.clone(),
                CACHE_MAX_SIZE_IMAGE_MB.id.clone(),
                CACHE_MAX_SIZE_BLURRED_COVER_MB.id.clone(),
                CACHE_MAX_SIZE_THUMBNAILS_MB.id.clone(),
                CACHE_MAX_SIZE_WASMTIME_MB.id.clone(),
                CACHE_MAX_SIZE_EXTENSION_DISK_MB.id.clone(),
                CACHE_MAX_SIZE_LOGS_MB.id.clone(),
            ],
        );
    }
}

struct ExtensionSourceResolver {
    state_manager: StateManager,
}

#[async_trait]
impl SourceResolver for ExtensionSourceResolver {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve(
        &self,
        song: &Song,
        is_prefetch: bool,
    ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn Error + Send + Sync>> {
        let extension_handler = self.state_manager.get_extension_handler();
        let ext_name = song.song.as_ref().and_then(|s| s.extension.as_deref());

        if let Some(ext) = ext_name
            && let Some(extension) = extension_handler
                .get_extensions_with_scope(ExtensionProviderScope::PlaybackDetails)
                .await
                .get(ext)
                .await
            && let Ok(resp) = extension
                .playback_details_requested(PlaybackDetailsRequestedRequest {
                    song: Some(song.clone()),
                    is_prefetch,
                })
                .await
            && !resp.url.is_empty()
        {
            return Ok(resp);
        }
        Err(Box::new(PlayerError::NoSrcFound(Box::new(song.clone()))))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve_fallback(
        &self,
        song: &Song,
        is_prefetch: bool,
    ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn Error + Send + Sync>> {
        self.resolve_fallback_excluding(song, is_prefetch, &[])
            .await
            .map(|res| res.response)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve_fallback_excluding(
        &self,
        song: &Song,
        is_prefetch: bool,
        excluded_extensions: &[String],
    ) -> Result<FallbackResolution, Box<dyn Error + Send + Sync>> {
        let extension_handler = self.state_manager.get_extension_handler();
        let ext_name = song.song.as_ref().and_then(|s| s.extension.as_deref());

        let extensions = extension_handler
            .get_extensions_with_scope(ExtensionProviderScope::PlaybackDetails)
            .await;
        let mut stream = extensions.with(|ext| {
            let song = song.clone();
            let excluded = excluded_extensions.to_vec();
            async move {
                let pkg = ext.get_package_name().to_string();
                if ext_name == Some(pkg.as_str()) || excluded.iter().any(|e| e == &pkg) {
                    return None;
                }
                // Bypass youtube.js's innertube.music.search (which frequently
                // returns HTTP 403) by resolving a watch videoId via standard
                // YouTube web search first.
                if pkg == YOUTUBE_EXTENSION_ID && !song_has_youtube_id(&song) {
                    if let Some(video_id) = search_youtube_video_id(&song).await {
                        let lookup_song = build_youtube_lookup_song(&song, &video_id);
                        match ext
                            .playback_details_requested(PlaybackDetailsRequestedRequest {
                                song: Some(lookup_song),
                                is_prefetch,
                            })
                            .await
                        {
                            Ok(resp) if !resp.url.is_empty() => return Some((pkg, resp)),
                            Ok(_) => {}
                            Err(err) => {
                                error!(
                                    error = %err,
                                    "Failed to fetch playback details for videoId '{}' from {}",
                                    video_id, pkg
                                );
                            }
                        }
                    }
                }
                match ext
                    .playback_details_requested(PlaybackDetailsRequestedRequest {
                        song: Some(song),
                        is_prefetch,
                    })
                    .await
                {
                    Ok(resp) if !resp.url.is_empty() => Some((pkg, resp)),
                    Ok(_) => None,
                    Err(err) => {
                        error!(
                            error = %err,
                            "Failed to fetch playback details from fallback extension {}",
                            pkg
                        );
                        None
                    }
                }
            }
            .in_current_span()
        });
        while let Some(res) = stream.next().await {
            if let Some((pkg, response)) = res {
                return Ok(FallbackResolution {
                    extension: Some(pkg),
                    response,
                });
            }
        }
        Err(Box::new(PlayerError::NoSrcFound(Box::new(song.clone()))))
    }
}

#[async_trait]
impl Hook for PlayerHook {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_startup(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let player_handler = state_manager.plugins.get::<PlayerHandler>();
        player_handler.set_resolver(Arc::new(ExtensionSourceResolver {
            state_manager: state_manager.clone(),
        }));
        player_handler
            .autoplay
            .set_resolver(Arc::new(ExtensionAutoplayResolver {
                state_manager: state_manager.clone(),
            }));
        Self::bind_autoplay_preferences(state_manager, &player_handler);
        Self::bind_playback_audio_preferences(state_manager, &player_handler);
        Self::bind_audio_cache_preferences(state_manager, &player_handler);
        Self::bind_player_data_events(state_manager, &player_handler);
        Self::bind_player_ui_events(state_manager, &player_handler);
        let sm_recs = state_manager.clone();
        state_manager
            .get_preference_config()
            .on_preference_changed
            .listen_filtered_immediate(
                move |_| {
                    sm_recs.get_recommendation_service().invalidate_cache();
                },
                vec![
                    RECOMMENDATION_ENGINE_MODE.id.clone(),
                    RECOMMENDATION_EXPLORATION_RATIO.id.clone(),
                    RECOMMENDATION_VIBE.id.clone(),
                    RECOMMENDATION_LANGUAGE_MODE.id.clone(),
                    RECOMMENDATION_PREFERRED_LANGUAGES.id.clone(),
                    RECOMMENDATION_PREFERRED_GENRES.id.clone(),
                    RECOMMENDATION_ONLINE_DISCOVERY.id.clone(),
                ],
            );
        let persist_playback_state = state_manager
            .get_preference_config()
            .load(&PERSIST_PLAYBACK_STATE)
            .value::<bool>()
            .unwrap_or(false);
        Self::bind_extension_players(state_manager, &player_handler, persist_playback_state);

        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_exit(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let preferences = state_manager.get_preference_config();
        let should_clear = preferences
            .load(&CLEAR_QUEUE)
            .value::<bool>()
            .unwrap_or(false);
        if should_clear {
            let player_handler = state_manager.plugins.get::<PlayerHandler>();
            // Call twice to also clear the current song
            player_handler.clear_queue().await;
            player_handler.clear_queue().await;
        }
        Ok(())
    }
}
