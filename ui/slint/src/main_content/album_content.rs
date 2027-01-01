use extensions::Extension;
use extensions_proto::moosync::types::{ExtensionProviderScope, RequestedAlbumSongsRequest};
use slint::{ComponentHandle, ModelRc};
use songs_proto::moosync::types::{Album, GetSongOptions, Song};
use state_manager::StateManager;

use crate::{
    AlbumContentPageProps, AlbumsPageProps, AppCallbacks, ExtensionProviderItem, MainWindow,
    SongDetailAction, SongModel,
    error::UiError,
    pages::PageHandler,
    utils::{
        EntityContentCoordinator, EntitySongProvider, IntoVec, is_usable_cover_path,
        load_or_fetch_image,
    },
};

#[derive(Clone)]
pub struct AlbumSongProvider;

#[async_trait::async_trait]
impl EntitySongProvider for AlbumSongProvider {
    type Entity = Album;

    #[tracing::instrument(level = "debug", skip_all)]
    fn extension_scope() -> Option<ExtensionProviderScope> {
        Some(ExtensionProviderScope::AlbumSongs)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_entity(main_window: &MainWindow) -> (Album, String) {
        let album: Album = main_window
            .global::<AlbumsPageProps>()
            .get_selected_album()
            .into();
        let extension = album.extension.clone().unwrap_or_default();
        (album, extension)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_songs(main_window: &MainWindow) -> Vec<SongModel> {
        main_window
            .global::<AlbumContentPageProps>()
            .get_songs()
            .into_vec()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_songs(main_window: &MainWindow, model: ModelRc<SongModel>) {
        main_window
            .global::<AlbumContentPageProps>()
            .set_songs(model);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_extensions(main_window: &MainWindow) -> ModelRc<ExtensionProviderItem> {
        main_window
            .global::<AlbumContentPageProps>()
            .get_extension_providers()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_extensions(main_window: &MainWindow, extensions: ModelRc<ExtensionProviderItem>) {
        main_window
            .global::<AlbumContentPageProps>()
            .set_extension_providers(extensions);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_loading(main_window: &MainWindow, loading: bool) {
        main_window
            .global::<AlbumContentPageProps>()
            .set_is_loading(loading);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_local_songs(
        state_manager: &StateManager,
        album: Album,
    ) -> Result<Vec<Song>, UiError> {
        let has_id = album
            .album_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty());
        let has_name = album
            .album_name
            .as_deref()
            .is_some_and(|name| !name.trim().is_empty());
        if !has_id && !has_name {
            return Ok(Vec::new());
        }
        let database = state_manager.get_database();
        let options = GetSongOptions {
            album: Some(album),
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
        album: Album,
        page_token: Option<String>,
    ) -> Result<(Vec<Song>, Option<String>), UiError> {
        let resp = ext
            .get_album_songs(RequestedAlbumSongsRequest {
                album: Some(album),
                page_token,
            })
            .await?;
        Ok((resp.songs, resp.next_page_token))
    }
}

pub struct AlbumContentPageHandler {
    main_window: MainWindow,
    state_manager: StateManager,
    coordinator: EntityContentCoordinator<AlbumSongProvider>,
}

impl AlbumContentPageHandler {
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
        let props = self.main_window.global::<AlbumsPageProps>();
        let mut selected = props.get_selected_album();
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
                    let props = window.global::<AlbumsPageProps>();
                    let mut current = props.get_selected_album();
                    if current.id == expected_id && current.title == expected_title {
                        current.coverPath = img;
                        props.set_selected_album(current);
                    }
                }
            },
        );
        if !image.size().is_empty() {
            selected.coverPath = image;
            props.set_selected_album(selected);
        }
    }
}

impl PageHandler for AlbumContentPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn initialize(&self) {
        let coordinator = self.coordinator.clone();
        crate::slint_cb!(
            self.main_window.global::<AppCallbacks>(),
            on_toggle_album_content_extension,
            move |pkg, enabled| {
                coordinator.on_toggle_extension(pkg.to_string(), enabled);
            }
        );

        let coordinator = self.coordinator.clone();
        crate::slint_cb!(
            self.main_window.global::<AppCallbacks>(),
            on_load_more_album_content,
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
