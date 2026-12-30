use extensions::Extension;
use extensions_proto::moosync::types::{ExtensionProviderScope, RequestedPlaylistSongsRequest};
use slint::{ComponentHandle, ModelRc};
use songs_proto::moosync::types::{GetSongOptions, Playlist, Song};
use state_manager::{StateManager, playlist_cache};

use crate::{
    AppCallbacks, ExtensionProviderItem, MainWindow, PlaylistContentPageProps, PlaylistsPageProps,
    SongDetailAction, SongModel,
    error::UiError,
    pages::PageHandler,
    utils::{
        EntityContentCoordinator, EntitySongProvider, IntoVec, is_usable_cover_path,
        load_or_fetch_image,
    },
};

#[derive(Clone)]
pub struct PlaylistSongProvider;

#[async_trait::async_trait]
impl EntitySongProvider for PlaylistSongProvider {
    type Entity = Playlist;

    #[tracing::instrument(level = "debug", skip_all)]
    fn extension_scope() -> Option<ExtensionProviderScope> {
        Some(ExtensionProviderScope::PlaylistSongs)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_entity(main_window: &MainWindow) -> (Playlist, String) {
        let playlist: Playlist = main_window
            .global::<PlaylistsPageProps>()
            .get_selected_playlist()
            .into();
        let extension = playlist.extension.clone().unwrap_or_default();
        (playlist, extension)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_songs(main_window: &MainWindow) -> Vec<SongModel> {
        main_window
            .global::<PlaylistContentPageProps>()
            .get_songs()
            .into_vec()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_songs(main_window: &MainWindow, model: ModelRc<SongModel>) {
        main_window
            .global::<PlaylistContentPageProps>()
            .set_songs(model);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_extensions(main_window: &MainWindow) -> ModelRc<ExtensionProviderItem> {
        main_window
            .global::<PlaylistContentPageProps>()
            .get_extension_providers()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_extensions(main_window: &MainWindow, extensions: ModelRc<ExtensionProviderItem>) {
        main_window
            .global::<PlaylistContentPageProps>()
            .set_extension_providers(extensions);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_loading(main_window: &MainWindow, loading: bool) {
        main_window
            .global::<PlaylistContentPageProps>()
            .set_is_loading(loading);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_local_songs(
        state_manager: &StateManager,
        playlist: Playlist,
    ) -> Result<Vec<Song>, UiError> {
        if recommendations::is_taste_mix_playlist_id(playlist.playlist_id.as_deref()) {
            let id = playlist.playlist_id.unwrap_or_default();
            return Ok(state_manager
                .get_recommendation_service()
                .get_taste_mix_songs(
                    &state_manager.get_database(),
                    &state_manager.get_preference_config(),
                    &id,
                )
                .await);
        }
        let database = state_manager.get_database();
        let options = GetSongOptions {
            playlist: Some(playlist),
            ..Default::default()
        };
        database
            .get_songs_by_options(options)
            .await
            .map_err(|e| e.into())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_extension_songs(
        ext: &Extension,
        playlist: Playlist,
        page_token: Option<String>,
    ) -> Result<(Vec<Song>, Option<String>), UiError> {
        let resp = ext
            .get_playlist_songs(RequestedPlaylistSongsRequest {
                id: playlist.playlist_id.unwrap_or_default(),
                refresh: false,
                page_token,
            })
            .await?;
        Ok((resp.songs, resp.next_page_token))
    }
}

pub struct PlaylistContentPageHandler {
    main_window: MainWindow,
    state_manager: StateManager,
    coordinator: EntityContentCoordinator<PlaylistSongProvider>,
}

impl PlaylistContentPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(main_window: &MainWindow, state_manager: &StateManager) -> Self {
        Self {
            main_window: main_window.clone_strong(),
            state_manager: state_manager.clone(),
            coordinator: EntityContentCoordinator::new(main_window, state_manager),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn ensure_selected_cover_loaded(&self) {
        let props = self.main_window.global::<PlaylistsPageProps>();
        let mut selected = props.get_selected_playlist();
        if !selected.coverPath.size().is_empty() {
            return;
        }
        let cover_url = selected.coverPathUrl.to_string();
        if !is_usable_cover_path(&cover_url) {
            return;
        }
        let expected_id = selected.id.clone();
        let expected_title = selected.title.clone();
        let weak = self.main_window.as_weak();
        let image = load_or_fetch_image(
            &cover_url,
            &self.state_manager.get_cache_dir(),
            move |img| {
                if let Some(window) = weak.upgrade() {
                    let props = window.global::<PlaylistsPageProps>();
                    let mut current = props.get_selected_playlist();
                    if current.id == expected_id && current.title == expected_title {
                        current.coverPath = img;
                        props.set_selected_playlist(current);
                    }
                }
            },
        );
        if !image.size().is_empty() {
            selected.coverPath = image;
            props.set_selected_playlist(selected);
        }
    }
}

impl PageHandler for PlaylistContentPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn initialize(&self) {
        self.main_window
            .global::<PlaylistContentPageProps>()
            .set_can_cache_playlist(playlist_cache::is_available(&self.state_manager));
        let weak = self.main_window.as_weak();
        let state_manager = self.state_manager.clone();
        self.state_manager
            .get_extension_handler()
            .on_extensions_updated
            .listen(move |()| {
                let is_available = playlist_cache::is_available(&state_manager);
                let _ = weak.upgrade_in_event_loop(move |main_window| {
                    main_window
                        .global::<PlaylistContentPageProps>()
                        .set_can_cache_playlist(is_available);
                });
            });

        let coordinator = self.coordinator.clone();
        crate::slint_cb!(
            self.main_window.global::<AppCallbacks>(),
            on_toggle_playlist_content_extension,
            move |pkg, enabled| {
                coordinator.on_toggle_extension(pkg.to_string(), enabled);
            }
        );

        let coordinator = self.coordinator.clone();
        crate::slint_cb!(
            self.main_window.global::<AppCallbacks>(),
            on_load_more_playlist_content,
            move || {
                coordinator.on_load_more_songs();
            }
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_show(&self) {
        self.ensure_selected_cover_loaded();
        self.coordinator.on_show();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_hide(&self) { self.coordinator.on_hide(); }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_song_detail_action(&self, action: SongDetailAction, songs: &[Song]) -> bool {
        self.coordinator.play_or_queue_all(action, songs.to_vec())
    }
}
