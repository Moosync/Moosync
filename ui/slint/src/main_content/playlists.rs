use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use extensions::{Extension, ExtensionGroupExt};
use extensions_proto::moosync::types::{
    ExtensionProviderScope, RequestedPlaylistSongsRequest, RequestedPlaylistsRequest,
};
use futures::StreamExt;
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
    },
};

const PLAYLISTS_CACHE_TTL: Duration = Duration::from_secs(300);

static PLAYLISTS_CACHE: LazyLock<Mutex<HashMap<PathBuf, (Instant, Vec<Playlist>)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// Counts invalidations, so that a load that was already running when the
/// playlists changed does not cache its outdated result.
static PLAYLISTS_CACHE_GENERATION: AtomicU64 = AtomicU64::new(0);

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

/// Appends playlists whose non-empty `playlist_id` has not already been seen.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn append_unique_playlists(
    target: &mut Vec<Playlist>,
    seen_ids: &mut HashSet<String>,
    incoming: Vec<Playlist>,
) -> Vec<Playlist> {
    let mut added = Vec::new();
    for playlist in incoming {
        let keep = match playlist
            .playlist_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
        {
            Some(id) => seen_ids.insert(id.to_string()),
            None => true,
        };
        if keep {
            target.push(playlist.clone());
            added.push(playlist);
        }
    }
    added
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

    /// Fetches all local playlists from the database.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn get_local_playlists(
        state_manager: &StateManager,
    ) -> Result<Vec<Playlist>, UiError> {
        Self::get_db_playlists(state_manager).await
    }

    /// Requests playlists from a single extension and generates matching
    /// 600x600 collages when cover art is missing.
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
        for playlist in &mut playlists {
            playlist.extension = Some(detail.package_name.clone());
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

    /// Fetches both local and extension-provided playlists, deduplicating by
    /// `playlist_id`.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_entities(state_manager: &StateManager) -> Result<Vec<Playlist>, UiError> {
        let mut playlists = Vec::new();
        let mut seen_ids = HashSet::new();
        match Self::get_local_playlists(state_manager).await {
            Ok(local) => {
                append_unique_playlists(&mut playlists, &mut seen_ids, local);
            }
            Err(e) => tracing::error!("Failed to fetch local playlists: {:?}", e),
        }
        match Self::get_extension_playlists(state_manager).await {
            Ok(extension) => {
                append_unique_playlists(&mut playlists, &mut seen_ids, extension);
            }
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

    /// Streams local DB playlists first, then extension playlists as each
    /// extension responds, deduplicating by `playlist_id`.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn load_playlists_incrementally(weak: Weak<MainWindow>, state_manager: StateManager) {
        let generation = Self::playlists_cache_generation();
        let mut combined_playlists = Vec::new();
        let mut seen_ids = HashSet::new();
        match PlaylistListProvider::get_db_playlists(&state_manager).await {
            Ok(local) => {
                let added = append_unique_playlists(&mut combined_playlists, &mut seen_ids, local);
                let state_manager_ui = state_manager.clone();
                let _ = weak.upgrade_in_event_loop(move |main_window| {
                    if main_window.global::<AppProps>().get_active_page() != Pages::Playlists {
                        return;
                    }
                    let models: Vec<PlaylistModel> = added
                        .into_iter()
                        .map(PlaylistListProvider::to_model)
                        .collect();
                    let model = make_lazy_card_model(&main_window, &state_manager_ui, models);
                    PlaylistListProvider::set_models(&main_window, model);
                });
            }
            Err(e) => tracing::error!("Failed to fetch local playlists: {:?}", e),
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
                    let added = append_unique_playlists(
                        &mut combined_playlists,
                        &mut seen_ids,
                        ext_playlists,
                    );
                    if !added.is_empty() {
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
                            current.extend(added.into_iter().map(PlaylistListProvider::to_model));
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

        Self::write_cached_playlists(cache_dir, combined_playlists, generation);
        let _ = weak.upgrade_in_event_loop(move |main_window| {
            main_window
                .global::<PlaylistsPageProps>()
                .set_is_loading(false);
        });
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
        ext_handler.on_extensions_updated.listen(move |()| {
            Self::invalidate_cache_for(&cache_dir_ext);
        });
        let cache_dir_acct = self.state_manager.get_cache_dir();
        ext_handler.on_accounts_updated.listen(move |_| {
            Self::invalidate_cache_for(&cache_dir_acct);
        });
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
    fn on_hide(&self) { PlaylistListProvider::clear_models(&self.main_window); }
}
