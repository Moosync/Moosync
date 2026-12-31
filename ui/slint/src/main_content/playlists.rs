use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use extensions::{Extension, ExtensionGroupExt};
use extensions_proto::moosync::types::{
    ExtensionProviderScope, RequestedPlaylistSongsRequest, RequestedPlaylistsRequest,
};
use futures::StreamExt;
use preferences::keys::{
    RECOMMENDATION_ENGINE_MODE, RECOMMENDATION_EXPLORATION_RATIO, RECOMMENDATION_LANGUAGE_MODE,
    RECOMMENDATION_ONLINE_DISCOVERY, RECOMMENDATION_PREFERRED_GENRES,
    RECOMMENDATION_PREFERRED_LANGUAGES, RECOMMENDATION_VIBE,
};
use slint::{ComponentHandle, ModelRc, Weak};
use songs_proto::moosync::types::{GetSongOptions, Playlist, Song};
use state_manager::StateManager;
use tracing::Instrument;

use crate::{
    AppProps, ContextMenuCallbacks, MainWindow, Pages, PlaylistModel, PlaylistsPageProps,
    error::UiError,
    pages::PageHandler,
    utils::{
        EntityListProvider, IntoVec, build_playlist_context_menu_items, generate_collage_image,
        handle_extension_context_action, is_usable_cover_path, make_lazy_card_model,
        record_playlist_adds,
    },
};

const PLAYLISTS_CACHE_TTL: Duration = Duration::from_secs(300);
const YOUTUBE_PROBE_CACHE_TTL: Duration = Duration::from_secs(600);
const MAX_PLAYLIST_SAVE_PAGES: usize = 20;
const MAX_PLAYLIST_SAVE_SONGS: usize = 1_000;

static PLAYLISTS_CACHE: LazyLock<Mutex<HashMap<PathBuf, (Instant, Vec<Playlist>)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// Counts invalidations, so that a load that was already running when the
/// playlists changed does not cache its outdated result.
static PLAYLISTS_CACHE_GENERATION: AtomicU64 = AtomicU64::new(0);
static YOUTUBE_PROBE_CACHE: LazyLock<Mutex<HashMap<String, (Instant, bool)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub struct PlaylistListProvider;

/// Extracts up to `max_count` distinct non-empty cover art URLs or paths from a
/// list of songs.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn extract_song_covers(songs: &[Song], max_count: usize) -> Vec<String> {
    let mut covers = Vec::with_capacity(max_count);
    for song in songs {
        let candidate = song
            .song
            .as_ref()
            .and_then(|inner| {
                inner
                    .song_cover_path_high
                    .as_deref()
                    .filter(|path| is_usable_cover_path(path))
                    .or_else(|| {
                        inner
                            .song_cover_path_low
                            .as_deref()
                            .filter(|path| is_usable_cover_path(path))
                    })
            })
            .or_else(|| {
                song.album.as_ref().and_then(|album| {
                    album
                        .album_coverpath_high
                        .as_deref()
                        .filter(|path| is_usable_cover_path(path))
                        .or_else(|| {
                            album
                                .album_coverpath_low
                                .as_deref()
                                .filter(|path| is_usable_cover_path(path))
                        })
                })
            });
        if let Some(cover) = candidate {
            let cover_string = cover.to_string();
            if !covers.contains(&cover_string) {
                covers.push(cover_string);
                if covers.len() >= max_count {
                    break;
                }
            }
        }
    }
    covers
}

/// Picks the first non-empty cover art URL or path from a list of songs.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn extract_first_song_cover(songs: &[Song]) -> Option<String> {
    extract_song_covers(songs, 1).into_iter().next()
}

/// Identifies YouTube account video playlists (Watch Later / Liked Videos) that
/// should be hidden from the music Playlists view.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn is_non_music_youtube_playlist(playlist: &Playlist) -> bool {
    if playlist.extension.as_deref() != Some("app.moosync.youtube.js") {
        return false;
    }
    if let Some(id) = playlist.playlist_id.as_deref() {
        let suffix = id.rsplit(':').next().unwrap_or(id).to_ascii_uppercase();
        if matches!(suffix.as_str(), "WL" | "VLWL" | "LL" | "VLLL") {
            return true;
        }
    }
    let name = playlist.playlist_name.trim().to_ascii_lowercase();
    matches!(name.as_str(), "watch later" | "liked videos")
}

impl PlaylistListProvider {
    /// Fetches database playlists only, generating consistent 600x600 collages
    /// for playlists without custom covers (and `favorites`).
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn get_db_playlists(
        state_manager: &StateManager,
    ) -> Result<Vec<Playlist>, UiError> {
        let database = state_manager.get_database();
        let cache_dir = state_manager.get_cache_dir();
        let mut playlists = database.get_playlists(Playlist::default(), false).await?;
        for playlist in &mut playlists {
            let has_cover = playlist
                .playlist_coverpath
                .as_deref()
                .is_some_and(is_usable_cover_path);
            let is_favorites = playlist.playlist_id.as_deref() == Some("favorites");
            if !has_cover || is_favorites {
                let options = GetSongOptions {
                    playlist: Some(playlist.clone()),
                    ..Default::default()
                };
                match database.get_songs_by_options(options).await {
                    Ok(songs) => {
                        let covers = extract_song_covers(&songs, 4);
                        if let Some(collage) = generate_collage_image(&covers, &cache_dir).await {
                            playlist.playlist_coverpath =
                                Some(collage.to_string_lossy().to_string());
                        } else if !has_cover {
                            if let Some(cover) = extract_first_song_cover(&songs) {
                                playlist.playlist_coverpath = Some(cover);
                            }
                        }
                    }
                    Err(error) => {
                        tracing::debug!(
                            "Failed to load songs for playlist cover fallback '{}': {:?}",
                            playlist.playlist_name,
                            error
                        );
                    }
                }
            }
        }
        Ok(playlists)
    }

    /// Generates Taste Mix playlists and their 600x600 collages.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn get_taste_mix_playlists(state_manager: &StateManager) -> Vec<Playlist> {
        let database = state_manager.get_database();
        let cache_dir = state_manager.get_cache_dir();
        let prefs = state_manager.get_preference_config();
        let rec_service = state_manager.get_recommendation_service();
        let mut taste_playlists = rec_service.get_taste_mix_playlists(&prefs).await;
        for mix in &mut taste_playlists {
            if let Some(id) = mix.playlist_id.as_deref() {
                let songs = rec_service.get_taste_mix_songs(&database, &prefs, id).await;
                let covers = extract_song_covers(&songs, 4);
                if let Some(collage) = generate_collage_image(&covers, &cache_dir).await {
                    mix.playlist_coverpath = Some(collage.to_string_lossy().to_string());
                }
            }
        }
        taste_playlists
    }

    /// Fetches all local playlists from the database plus Taste Mixes.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn get_local_playlists(
        state_manager: &StateManager,
    ) -> Result<Vec<Playlist>, UiError> {
        let mut playlists = Self::get_db_playlists(state_manager).await?;
        playlists.extend(Self::get_taste_mix_playlists(state_manager).await);
        Ok(playlists)
    }

    /// Requests playlists from a single extension, filtering empty/non-music
    /// YouTube video playlists and generating matching 600x600 collages.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_extension_playlists(
        ext: &Extension,
        cache_dir: &Path,
    ) -> Result<Vec<Playlist>, UiError> {
        let detail = ext.get_extension_detail();
        let resp = ext
            .get_playlists(RequestedPlaylistsRequest { refresh: false })
            .await?;
        let mut playlists = resp.playlists;
        for p in &mut playlists {
            p.extension = Some(detail.package_name.clone());
        }

        if detail.package_name == "app.moosync.youtube.js" {
            playlists.retain(|playlist| !is_non_music_youtube_playlist(playlist));
            let cache_dir_buf = cache_dir.to_path_buf();
            let results = futures::stream::iter(playlists)
                .map(|mut playlist| {
                    let cache_dir = cache_dir_buf.clone();
                    async move {
                        let Some(id) = playlist.playlist_id.clone() else {
                            return Some(playlist);
                        };
                        let cached_has_songs = {
                            let guard = YOUTUBE_PROBE_CACHE.lock().unwrap();
                            guard
                                .get(&id)
                                .filter(|(ts, _)| ts.elapsed() < YOUTUBE_PROBE_CACHE_TTL)
                                .map(|(_, has_songs)| *has_songs)
                        };
                        if cached_has_songs == Some(false) {
                            return None;
                        }
                        match ext
                            .get_playlist_songs(RequestedPlaylistSongsRequest {
                                id: id.clone(),
                                refresh: false,
                                page_token: None,
                            })
                            .await
                        {
                            Ok(songs_resp) if songs_resp.songs.is_empty() => {
                                YOUTUBE_PROBE_CACHE
                                    .lock()
                                    .unwrap()
                                    .insert(id, (Instant::now(), false));
                                None
                            }
                            Ok(songs_resp) => {
                                YOUTUBE_PROBE_CACHE
                                    .lock()
                                    .unwrap()
                                    .insert(id, (Instant::now(), true));
                                if playlist.playlist_song_count == 0.0 {
                                    playlist.playlist_song_count = songs_resp.songs.len() as f64;
                                }
                                let has_cover = playlist
                                    .playlist_coverpath
                                    .as_deref()
                                    .is_some_and(|path| !path.trim().is_empty());
                                if !has_cover {
                                    let covers = extract_song_covers(&songs_resp.songs, 4);
                                    if let Some(collage) =
                                        generate_collage_image(&covers, &cache_dir).await
                                    {
                                        playlist.playlist_coverpath =
                                            Some(collage.to_string_lossy().to_string());
                                    }
                                }
                                Some(playlist)
                            }
                            Err(_) => Some(playlist),
                        }
                    }
                    .in_current_span()
                })
                .buffer_unordered(6)
                .collect::<Vec<_>>()
                .await;
            return Ok(results.into_iter().flatten().collect());
        }

        let cache_dir_buf = cache_dir.to_path_buf();
        let playlists = futures::stream::iter(playlists)
            .map(|mut playlist| {
                let cache_dir = cache_dir_buf.clone();
                async move {
                    let has_cover = playlist
                        .playlist_coverpath
                        .as_deref()
                        .is_some_and(|path| !path.trim().is_empty());
                    if has_cover {
                        return playlist;
                    }
                    let Some(id) = playlist.playlist_id.clone() else {
                        return playlist;
                    };
                    if let Ok(songs_resp) = ext
                        .get_playlist_songs(RequestedPlaylistSongsRequest {
                            id,
                            refresh: false,
                            page_token: None,
                        })
                        .await
                    {
                        if !songs_resp.songs.is_empty() {
                            if playlist.playlist_song_count == 0.0 {
                                playlist.playlist_song_count = songs_resp.songs.len() as f64;
                            }
                            let covers = extract_song_covers(&songs_resp.songs, 4);
                            if let Some(collage) = generate_collage_image(&covers, &cache_dir).await
                            {
                                playlist.playlist_coverpath =
                                    Some(collage.to_string_lossy().to_string());
                            } else if let Some(cover) = extract_first_song_cover(&songs_resp.songs)
                            {
                                playlist.playlist_coverpath = Some(cover);
                            }
                        }
                    }
                    playlist
                }
                .in_current_span()
            })
            .buffer_unordered(6)
            .collect::<Vec<_>>()
            .await;

        Ok(playlists)
    }

    /// Fetches playlists across all extensions supporting the `Playlists`
    /// scope.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_extension_playlists(
        state_manager: &StateManager,
    ) -> Result<Vec<Playlist>, UiError> {
        let mut playlists = Vec::new();
        let cache_dir = state_manager.get_cache_dir();
        let ext_handler = state_manager.get_extension_handler();
        let playlist_extensions = ext_handler
            .get_extensions_with_scope(ExtensionProviderScope::Playlists)
            .await;
        let mut stream = playlist_extensions.with(|ext| {
            let cache_dir = cache_dir.clone();
            async move {
                (
                    ext.clone(),
                    Self::fetch_extension_playlists(&ext, &cache_dir).await,
                )
            }
            .in_current_span()
        });
        while let Some((ext, res)) = stream.next().await {
            match res {
                Ok(ext_playlists) => playlists.extend(ext_playlists),
                Err(e) => {
                    tracing::error!(
                        "Failed to fetch playlists from extension {}: {:?}",
                        ext.get_package_name(),
                        e
                    );
                }
            }
        }
        Ok(playlists)
    }
}

#[async_trait::async_trait]
impl EntityListProvider for PlaylistListProvider {
    type Entity = Playlist;
    type EntityModel = PlaylistModel;

    /// Returns the display name of the entity provider.
    #[tracing::instrument(level = "debug", skip_all)]
    fn name() -> &'static str { "Playlists" }

    /// Updates the playlists model on the `PlaylistsPageProps` global.
    #[tracing::instrument(level = "debug", skip_all)]
    fn set_models(main_window: &MainWindow, model: ModelRc<PlaylistModel>) {
        main_window
            .global::<PlaylistsPageProps>()
            .set_playlists(model);
    }

    /// Updates the loading state on the `PlaylistsPageProps` global.
    #[tracing::instrument(level = "debug", skip_all)]
    fn set_loading(main_window: &MainWindow, loading: bool) {
        main_window
            .global::<PlaylistsPageProps>()
            .set_is_loading(loading);
    }

    /// Fetches both local and extension-provided playlists.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_entities(state_manager: &StateManager) -> Result<Vec<Playlist>, UiError> {
        let mut playlists = Vec::new();
        match Self::get_local_playlists(state_manager).await {
            Ok(local) => playlists.extend(local),
            Err(e) => tracing::error!("Failed to fetch local playlists: {:?}", e),
        }
        match Self::get_extension_playlists(state_manager).await {
            Ok(extension) => playlists.extend(extension),
            Err(e) => tracing::error!("Failed to fetch extension playlists: {:?}", e),
        }
        Ok(playlists)
    }
}

pub struct PlaylistsPageHandler {
    main_window: MainWindow,
    state_manager: StateManager,
}

impl PlaylistsPageHandler {
    /// Creates a new `PlaylistsPageHandler` bound to the main window and state
    /// manager.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(main_window: &MainWindow, state_manager: &StateManager) -> Self {
        Self {
            main_window: main_window.clone_strong(),
            state_manager: state_manager.clone(),
        }
    }

    /// Invalidates cached playlists for `cache_dir` so the next view load or
    /// refresh fetches fresh data.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn invalidate_cache_for(cache_dir: &Path) {
        let mut cache = PLAYLISTS_CACHE.lock().unwrap();
        PLAYLISTS_CACHE_GENERATION.fetch_add(1, Ordering::SeqCst);
        cache.remove(cache_dir);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn read_cached_playlists(cache_dir: &Path) -> Option<Vec<Playlist>> {
        let guard = PLAYLISTS_CACHE.lock().unwrap();
        let (stored_at, playlists) = guard.get(cache_dir)?;
        (stored_at.elapsed() < PLAYLISTS_CACHE_TTL).then(|| playlists.clone())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn playlists_cache_generation() -> u64 { PLAYLISTS_CACHE_GENERATION.load(Ordering::SeqCst) }

    /// Caches `playlists` unless they were invalidated after `generation`, the
    /// generation read before loading them.
    #[tracing::instrument(level = "debug", skip_all)]
    fn write_cached_playlists(cache_dir: PathBuf, playlists: Vec<Playlist>, generation: u64) {
        let mut cache = PLAYLISTS_CACHE.lock().unwrap();
        if Self::playlists_cache_generation() == generation {
            cache.insert(cache_dir, (Instant::now(), playlists));
        }
    }

    /// Streams local DB playlists first, then Taste Mixes, then extension
    /// playlists as each extension responds.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn load_playlists_incrementally(weak: Weak<MainWindow>, state_manager: StateManager) {
        let generation = Self::playlists_cache_generation();
        let mut combined_playlists = Vec::new();
        match PlaylistListProvider::get_db_playlists(&state_manager).await {
            Ok(local) => {
                combined_playlists.extend(local.clone());
                let state_manager_ui = state_manager.clone();
                let _ = weak.upgrade_in_event_loop(move |main_window| {
                    if main_window.global::<AppProps>().get_active_page() != Pages::Playlists {
                        return;
                    }
                    let models: Vec<PlaylistModel> = local
                        .into_iter()
                        .map(PlaylistListProvider::to_model)
                        .collect();
                    let model = make_lazy_card_model(&main_window, &state_manager_ui, models);
                    PlaylistListProvider::set_models(&main_window, model);
                });
            }
            Err(e) => tracing::error!("Failed to fetch local playlists: {:?}", e),
        }

        if Self::has_taste_mixes(&state_manager) {
            let _ = weak.upgrade_in_event_loop(move |main_window| {
                main_window
                    .global::<PlaylistsPageProps>()
                    .set_is_loading_taste_mixes(true);
            });
            let taste_mixes = PlaylistListProvider::get_taste_mix_playlists(&state_manager).await;
            if !taste_mixes.is_empty() {
                combined_playlists.extend(taste_mixes.clone());
                let state_manager_ui = state_manager.clone();
                let _ = weak.upgrade_in_event_loop(move |main_window| {
                    if main_window.global::<AppProps>().get_active_page() != Pages::Playlists {
                        return;
                    }
                    let mut current = main_window
                        .global::<PlaylistsPageProps>()
                        .get_playlists()
                        .into_vec();
                    current.extend(taste_mixes.into_iter().map(PlaylistListProvider::to_model));
                    let model = make_lazy_card_model(&main_window, &state_manager_ui, current);
                    PlaylistListProvider::set_models(&main_window, model);
                });
            }
            let _ = weak.upgrade_in_event_loop(move |main_window| {
                main_window
                    .global::<PlaylistsPageProps>()
                    .set_is_loading_taste_mixes(false);
            });
        }

        let ext_handler = state_manager.get_extension_handler();
        let playlist_extensions = ext_handler
            .get_extensions_with_scope(ExtensionProviderScope::Playlists)
            .await;

        let cache_dir = state_manager.get_cache_dir();
        let mut stream = playlist_extensions.with(|ext| {
            let cache_dir = cache_dir.clone();
            async move {
                (
                    ext.clone(),
                    PlaylistListProvider::fetch_extension_playlists(&ext, &cache_dir).await,
                )
            }
            .in_current_span()
        });

        while let Some((ext, res)) = stream.next().await {
            match res {
                Ok(ext_playlists) => {
                    if !ext_playlists.is_empty() {
                        combined_playlists.extend(ext_playlists.clone());
                        let state_manager_ui = state_manager.clone();
                        let _ = weak.upgrade_in_event_loop(move |main_window| {
                            if main_window.global::<AppProps>().get_active_page()
                                != Pages::Playlists
                            {
                                return;
                            }
                            let mut current = main_window
                                .global::<PlaylistsPageProps>()
                                .get_playlists()
                                .into_vec();
                            current.extend(
                                ext_playlists
                                    .into_iter()
                                    .map(PlaylistListProvider::to_model),
                            );
                            let model =
                                make_lazy_card_model(&main_window, &state_manager_ui, current);
                            PlaylistListProvider::set_models(&main_window, model);
                        });
                    }
                }
                Err(e) => {
                    tracing::error!(
                        "Failed to fetch playlists from extension {}: {:?}",
                        ext.get_package_name(),
                        e
                    );
                }
            }
        }

        Self::write_cached_playlists(cache_dir.clone(), combined_playlists, generation);
        let _ = weak.upgrade_in_event_loop(move |main_window| {
            let props = main_window.global::<PlaylistsPageProps>();
            props.set_is_loading_taste_mixes(false);
            props.set_is_loading(false);
        });
    }

    /// Fetches all songs for a playlist (paginating remote extensions when
    /// needed) so the entire playlist can be saved locally.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_all_playlist_songs_for_save(
        state_manager: &StateManager,
        playlist: &Playlist,
        prefetched_songs: Option<Vec<Song>>,
    ) -> Vec<Song> {
        let playlist_id = playlist.playlist_id.as_deref().unwrap_or_default();
        if recommendations::is_taste_mix_playlist_id(playlist.playlist_id.as_deref()) {
            if let Some(songs) = prefetched_songs {
                if !songs.is_empty() {
                    return songs;
                }
            }
            return state_manager
                .get_recommendation_service()
                .get_taste_mix_songs(
                    &state_manager.get_database(),
                    &state_manager.get_preference_config(),
                    playlist_id,
                )
                .await;
        }

        let extension_id = playlist.extension.as_deref().unwrap_or_default().trim();
        if !extension_id.is_empty() {
            if let Ok(ext) = state_manager
                .get_extension_handler()
                .get_extension(extension_id)
            {
                let mut collected = Vec::new();
                let mut page_token: Option<String> = None;
                let mut visited_tokens = HashSet::new();
                let mut pages_fetched = 0;

                while pages_fetched < MAX_PLAYLIST_SAVE_PAGES
                    && collected.len() < MAX_PLAYLIST_SAVE_SONGS
                {
                    match ext
                        .get_playlist_songs(RequestedPlaylistSongsRequest {
                            id: playlist_id.to_string(),
                            refresh: false,
                            page_token: page_token.clone(),
                        })
                        .await
                    {
                        Ok(resp) => {
                            pages_fetched += 1;
                            collected.extend(resp.songs);
                            let Some(next) = resp.next_page_token.filter(|token| !token.is_empty())
                            else {
                                break;
                            };
                            if !visited_tokens.insert(next.clone()) {
                                break;
                            }
                            page_token = Some(next);
                        }
                        Err(error) => {
                            tracing::error!(
                                "Failed to fetch page for playlist '{}' from '{}': {:?}",
                                playlist.playlist_name,
                                extension_id,
                                error
                            );
                            break;
                        }
                    }
                }

                if !collected.is_empty() {
                    collected.truncate(MAX_PLAYLIST_SAVE_SONGS);
                    return collected;
                }
            }
            return prefetched_songs.unwrap_or_default();
        }

        if !playlist_id.is_empty() {
            if let Ok(local_songs) = state_manager
                .get_database()
                .get_playlist_songs(playlist_id)
                .await
            {
                if !local_songs.is_empty() {
                    return local_songs;
                }
            }
        }
        prefetched_songs.unwrap_or_default()
    }

    /// Saves any local, Taste Mix, or remote extension playlist into the local
    /// SQLite library with full album/artist/genre metadata enrichment.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn save_playlist_to_local_library(
        weak: Weak<MainWindow>,
        state_manager: StateManager,
        playlist: Playlist,
        prefetched_songs: Option<Vec<Song>>,
    ) {
        let playlist_name = if playlist.playlist_name.trim().is_empty() {
            "Saved Playlist".to_string()
        } else {
            playlist.playlist_name.trim().to_string()
        };
        crate::show_toast(
            &weak,
            format!("Saving '{playlist_name}' to local library..."),
        );

        let mut songs =
            Self::fetch_all_playlist_songs_for_save(&state_manager, &playlist, prefetched_songs)
                .await;
        if songs.is_empty() {
            crate::show_toast(
                &weak,
                format!("No songs found in '{playlist_name}' to save"),
            );
            return;
        }

        let extension_handler = state_manager.get_extension_handler();
        for song in &mut songs {
            if let Some(inner) = song.song.as_mut() {
                if inner.id.as_deref().is_some_and(|id| id.trim().is_empty()) {
                    inner.id = None;
                }
                let clears_extension = inner
                    .extension
                    .as_deref()
                    .and_then(|package_name| extension_handler.get_extension(package_name).ok())
                    .is_some_and(|extension| {
                        !extension.manifest.scopes.iter().any(|permission| {
                            permission.scope == ExtensionProviderScope::PlaybackDetails as i32
                        })
                    });
                if clears_extension {
                    inner.extension = None;
                }
            }
        }

        state_manager
            .get_recommendation_service()
            .enrich_songs_metadata(&mut songs)
            .await;

        let cache_dir = state_manager.get_cache_dir();
        let cover_path = playlist
            .playlist_coverpath
            .clone()
            .filter(|path| !path.trim().is_empty());
        let cover_path = match cover_path {
            Some(path) => Some(path),
            None => {
                let covers = extract_song_covers(&songs, 4);
                generate_collage_image(&covers, &cache_dir)
                    .await
                    .map(|path| path.to_string_lossy().to_string())
            }
        };

        let db = state_manager.get_database();
        let existing_local_id = db
            .get_playlists(
                Playlist {
                    playlist_name: playlist_name.clone(),
                    ..Default::default()
                },
                true,
            )
            .await
            .ok()
            .and_then(|matches| {
                matches.into_iter().find_map(|candidate| {
                    let is_local = candidate
                        .extension
                        .as_deref()
                        .is_none_or(|ext| ext.is_empty());
                    if is_local {
                        candidate.playlist_id
                    } else {
                        None
                    }
                })
            });

        let track_count = songs.len();
        let save_result = if let Some(existing_id) = existing_local_id {
            match db.add_to_playlist(&existing_id, &songs).await {
                Ok(added_songs) => {
                    record_playlist_adds(&db, &added_songs).await;
                    Ok(format!(
                        "Updated '{playlist_name}' in local library ({track_count} tracks)"
                    ))
                }
                Err(error) => Err(error),
            }
        } else {
            let local_playlist = Playlist {
                playlist_id: None,
                playlist_name: playlist_name.clone(),
                playlist_desc: playlist.playlist_desc.clone(),
                playlist_coverpath: cover_path,
                extension: None,
                library_item: Some(true),
                ..Default::default()
            };
            match db.create_playlist_with_songs(local_playlist, &songs).await {
                Ok(added_songs) => {
                    record_playlist_adds(&db, &added_songs).await;
                    Ok(format!(
                        "Saved '{playlist_name}' ({track_count} tracks) to local library!"
                    ))
                }
                Err(error) => Err(error),
            }
        };

        match save_result {
            Ok(message) => {
                state_manager
                    .get_recommendation_service()
                    .invalidate_cache();
                Self::invalidate_cache_for(&cache_dir);
                Self::refresh_playlists(weak.clone(), state_manager).await;
                crate::show_toast(&weak, message);
            }
            Err(error) => {
                tracing::error!(
                    "Failed to save playlist '{}' locally: {:?}",
                    playlist_name,
                    error
                );
                crate::show_toast(
                    &weak,
                    format!("Failed to save '{playlist_name}' to local library"),
                );
            }
        }
    }

    /// Handles a selected playlist context menu action.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn handle_playlist_action(
        weak: Weak<MainWindow>,
        state_manager: StateManager,
        playlists: Vec<Playlist>,
        action: String,
    ) {
        if handle_extension_context_action(&state_manager, &action).await {
            return;
        }
        if action == "save_playlist" {
            for playlist in playlists {
                Self::save_playlist_to_local_library(
                    weak.clone(),
                    state_manager.clone(),
                    playlist,
                    None,
                )
                .await;
            }
            return;
        }
        if action != "delete_playlist" {
            return;
        }

        let db = state_manager.get_database();
        for playlist in &playlists {
            if let Some(pid) = playlist.playlist_id.as_deref() {
                if let Err(e) = db.remove_playlist(pid).await {
                    tracing::error!("Failed to delete playlist '{}': {:?}", pid, e);
                }
            }
        }

        Self::invalidate_cache_for(&state_manager.get_cache_dir());
        Self::refresh_playlists(weak, state_manager).await;
    }

    /// Re-fetches all playlists and updates the playlists page model.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn refresh_playlists(weak: Weak<MainWindow>, state_manager: StateManager) {
        let cache_dir = state_manager.get_cache_dir();
        Self::invalidate_cache_for(&cache_dir);
        let generation = Self::playlists_cache_generation();
        match PlaylistListProvider::fetch_entities(&state_manager).await {
            Ok(playlists) => {
                Self::write_cached_playlists(cache_dir, playlists.clone(), generation);
                let _ = weak.upgrade_in_event_loop(move |main_window| {
                    if main_window.global::<AppProps>().get_active_page() != Pages::Playlists {
                        return;
                    }
                    let playlists: Vec<PlaylistModel> =
                        playlists.into_iter().map(PlaylistModel::from).collect();
                    let model = make_lazy_card_model(&main_window, &state_manager, playlists);
                    main_window
                        .global::<PlaylistsPageProps>()
                        .set_playlists(model);
                });
            }
            Err(e) => {
                tracing::error!("Failed to refresh playlists: {:?}", e);
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn has_taste_mixes(state_manager: &StateManager) -> bool {
        state_manager
            .get_extension_handler()
            .get_extension(recommendations::TASTE_EXPLORER_PACKAGE)
            .is_ok()
    }

    /// Reloads the playlists if the user is currently looking at them.
    #[tracing::instrument(level = "debug", skip_all)]
    fn refresh_if_visible(weak: &Weak<MainWindow>, state_manager: &StateManager) {
        let weak_refresh = weak.clone();
        let state_manager = state_manager.clone();
        let _ = weak.upgrade_in_event_loop(move |main_window| {
            if main_window.global::<AppProps>().get_active_page() == Pages::Playlists {
                tokio::spawn(
                    Self::refresh_playlists(weak_refresh, state_manager).in_current_span(),
                );
            }
        });
    }

    /// Wires Slint callbacks for building and dispatching playlist context menu
    /// actions.
    #[tracing::instrument(level = "debug", skip_all)]
    fn register_context_menu_callbacks(&self) {
        let main_window_weak = self.main_window.as_weak();
        let state_manager = self.state_manager.clone();

        crate::slint_cb!(
            self.main_window.global::<ContextMenuCallbacks>(),
            on_get_playlist_menu_items,
            move |playlist_models| {
                let Some(main_window) = main_window_weak.upgrade() else {
                    return ModelRc::default();
                };

                build_playlist_context_menu_items(
                    &main_window,
                    state_manager.clone(),
                    &playlist_models,
                )
            }
        );

        let state_manager = self.state_manager.clone();
        let main_window_weak = self.main_window.as_weak();
        crate::slint_cb!(
            self.main_window.global::<ContextMenuCallbacks>(),
            on_playlist_action,
            move |playlist_models, action_id| {
                if crate::utils::handle_toggle_extension_context_action(
                    &main_window_weak,
                    &action_id,
                ) {
                    return;
                }
                let playlists: Vec<Playlist> = playlist_models
                    .into_vec()
                    .into_iter()
                    .map(Playlist::from)
                    .collect();
                let action = action_id.to_string();
                let weak = main_window_weak.clone();
                let state_manager = state_manager.clone();

                tokio::spawn(
                    async move {
                        Self::handle_playlist_action(weak, state_manager, playlists, action).await;
                    }
                    .in_current_span(),
                );
            }
        );
    }
}

impl PageHandler for PlaylistsPageHandler {
    /// Initializes playlist context menu callbacks and cache invalidation
    /// hooks.
    #[tracing::instrument(level = "debug", skip_all)]
    fn initialize(&self) {
        self.register_context_menu_callbacks();
        let ext_handler = self.state_manager.get_extension_handler();
        let cache_dir_ext = self.state_manager.get_cache_dir();
        let weak_ext = self.main_window.as_weak();
        let state_manager_ext = self.state_manager.clone();
        let had_taste_mixes = AtomicBool::new(Self::has_taste_mixes(&self.state_manager));
        ext_handler.on_extensions_updated.listen(move |()| {
            Self::invalidate_cache_for(&cache_dir_ext);
            let has_taste_mixes = Self::has_taste_mixes(&state_manager_ext);
            let had_taste_mixes = had_taste_mixes.swap(has_taste_mixes, Ordering::SeqCst);
            if has_taste_mixes && !had_taste_mixes {
                Self::refresh_if_visible(&weak_ext, &state_manager_ext);
            }
        });
        let cache_dir_acct = self.state_manager.get_cache_dir();
        ext_handler.on_accounts_updated.listen(move |_| {
            Self::invalidate_cache_for(&cache_dir_acct);
        });
        let cache_dir_pref = self.state_manager.get_cache_dir();
        self.state_manager
            .get_preference_config()
            .on_preference_changed
            .listen_filtered_immediate(
                move |_| {
                    Self::invalidate_cache_for(&cache_dir_pref);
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
    }

    /// Loads playlists from cache when fresh, otherwise fetches incrementally.
    #[tracing::instrument(level = "debug", skip_all)]
    fn on_show(&self) {
        let cache_dir = self.state_manager.get_cache_dir();
        if let Some(cached) = Self::read_cached_playlists(&cache_dir) {
            let models: Vec<PlaylistModel> = cached
                .into_iter()
                .map(PlaylistListProvider::to_model)
                .collect();
            let model = make_lazy_card_model(&self.main_window, &self.state_manager, models);
            PlaylistListProvider::set_models(&self.main_window, model);
            PlaylistListProvider::set_loading(&self.main_window, false);
            return;
        }
        PlaylistListProvider::clear_models(&self.main_window);
        PlaylistListProvider::set_loading(&self.main_window, true);
        let weak = self.main_window.as_weak();
        let state_manager = self.state_manager.clone();
        tokio::spawn(
            async move {
                Self::load_playlists_incrementally(weak, state_manager).await;
            }
            .in_current_span(),
        );
    }

    /// Cleans up subscriptions when the page is hidden.
    #[tracing::instrument(level = "debug", skip_all)]
    fn on_hide(&self) {
        self.main_window
            .global::<PlaylistsPageProps>()
            .set_is_loading_taste_mixes(false);
        PlaylistListProvider::clear_models(&self.main_window);
    }
}
