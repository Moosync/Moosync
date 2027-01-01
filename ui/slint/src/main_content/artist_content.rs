use extensions::Extension;
use extensions_proto::moosync::types::{ExtensionProviderScope, RequestedArtistSongsRequest};
use slint::{ComponentHandle, ModelRc};
use songs_proto::moosync::types::{Artist, GetSongOptions, Song};
use state_manager::StateManager;

use crate::{
    AppCallbacks, ArtistContentPageProps, ArtistsPageProps, ExtensionProviderItem, MainWindow,
    SongDetailAction, SongModel,
    error::UiError,
    pages::PageHandler,
    utils::{
        EntityContentCoordinator, EntitySongProvider, IntoVec, is_usable_cover_path,
        load_or_fetch_image,
    },
};

#[derive(Clone)]
pub struct ArtistSongProvider;

#[async_trait::async_trait]
impl EntitySongProvider for ArtistSongProvider {
    type Entity = Artist;

    #[tracing::instrument(level = "debug", skip_all)]
    fn extension_scope() -> Option<ExtensionProviderScope> {
        Some(ExtensionProviderScope::ArtistSongs)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_entity(main_window: &MainWindow) -> (Artist, String) {
        let artist: Artist = main_window
            .global::<ArtistsPageProps>()
            .get_selected_artist()
            .into();
        let extension = artist.extension.clone().unwrap_or_default();
        (artist, extension)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_songs(main_window: &MainWindow) -> Vec<SongModel> {
        main_window
            .global::<ArtistContentPageProps>()
            .get_songs()
            .into_vec()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_songs(main_window: &MainWindow, model: ModelRc<SongModel>) {
        main_window
            .global::<ArtistContentPageProps>()
            .set_songs(model);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_extensions(main_window: &MainWindow) -> ModelRc<ExtensionProviderItem> {
        main_window
            .global::<ArtistContentPageProps>()
            .get_extension_providers()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_extensions(main_window: &MainWindow, extensions: ModelRc<ExtensionProviderItem>) {
        main_window
            .global::<ArtistContentPageProps>()
            .set_extension_providers(extensions);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_loading(main_window: &MainWindow, loading: bool) {
        main_window
            .global::<ArtistContentPageProps>()
            .set_is_loading(loading);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_local_songs(
        state_manager: &StateManager,
        artist: Artist,
    ) -> Result<Vec<Song>, UiError> {
        let has_id = artist
            .artist_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty());
        let has_name = artist
            .artist_name
            .as_deref()
            .is_some_and(|name| !name.trim().is_empty());
        if !has_id && !has_name {
            return Ok(Vec::new());
        }
        let database = state_manager.get_database();
        let options = GetSongOptions {
            artist: Some(artist),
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
        artist: Artist,
        page_token: Option<String>,
    ) -> Result<(Vec<Song>, Option<String>), UiError> {
        let resp = ext
            .get_artist_songs(RequestedArtistSongsRequest {
                artist: Some(artist),
                page_token,
            })
            .await?;
        Ok((resp.songs, resp.next_page_token))
    }
}

pub struct ArtistContentPageHandler {
    main_window: MainWindow,
    state_manager: StateManager,
    coordinator: EntityContentCoordinator<ArtistSongProvider>,
}

impl ArtistContentPageHandler {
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
        let props = self.main_window.global::<ArtistsPageProps>();
        let mut selected = props.get_selected_artist();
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
                    let props = window.global::<ArtistsPageProps>();
                    let mut current = props.get_selected_artist();
                    if current.id == expected_id && current.title == expected_title {
                        current.coverPath = img;
                        props.set_selected_artist(current);
                    }
                }
            },
        );
        if !image.size().is_empty() {
            selected.coverPath = image;
            props.set_selected_artist(selected);
        }
    }
}

impl PageHandler for ArtistContentPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn initialize(&self) {
        let coordinator = self.coordinator.clone();
        crate::slint_cb!(
            self.main_window.global::<AppCallbacks>(),
            on_toggle_artist_content_extension,
            move |pkg, enabled| {
                coordinator.on_toggle_extension(pkg.to_string(), enabled);
            }
        );

        let coordinator = self.coordinator.clone();
        crate::slint_cb!(
            self.main_window.global::<AppCallbacks>(),
            on_load_more_artist_content,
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
