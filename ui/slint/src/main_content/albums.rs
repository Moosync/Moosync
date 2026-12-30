use slint::{ComponentHandle, ModelRc};
use songs_proto::moosync::types::{Album, GetSongOptions};
use state_manager::StateManager;

use crate::{
    AlbumModel, AlbumsPageProps, ContextMenuCallbacks, MainWindow,
    error::UiError,
    main_content::playlists::extract_first_song_cover,
    pages::PageHandler,
    utils::{
        EntityListCoordinator, EntityListProvider, build_album_context_menu_items,
        dispatch_album_context_action, is_usable_cover_path,
    },
};

pub struct AlbumListProvider;

#[async_trait::async_trait]
impl EntityListProvider for AlbumListProvider {
    type Entity = Album;
    type EntityModel = AlbumModel;

    #[tracing::instrument(level = "debug", skip_all)]
    fn name() -> &'static str { "Albums" }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_models(main_window: &MainWindow, model: ModelRc<AlbumModel>) {
        main_window.global::<AlbumsPageProps>().set_albums(model);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_entities(state_manager: &StateManager) -> Result<Vec<Album>, UiError> {
        tracing::debug!("Fetching albums from database");
        let database = state_manager.get_database();
        let mut albums = database.get_albums(Album::default(), false).await?;
        for album in &mut albums {
            let has_high = album
                .album_coverpath_high
                .as_deref()
                .is_some_and(is_usable_cover_path);
            let has_low = album
                .album_coverpath_low
                .as_deref()
                .is_some_and(is_usable_cover_path);
            if !has_high && !has_low {
                let options = GetSongOptions {
                    album: Some(album.clone()),
                    ..Default::default()
                };
                match database.get_songs_by_options(options).await {
                    Ok(songs) => {
                        if let Some(cover) = extract_first_song_cover(&songs) {
                            album.album_coverpath_high = Some(cover.clone());
                            album.album_coverpath_low = Some(cover);
                        }
                    }
                    Err(error) => {
                        tracing::debug!(
                            "Failed to load songs for album cover fallback '{:?}': {:?}",
                            album.album_name,
                            error
                        );
                    }
                }
            }
        }
        Ok(albums)
    }
}

pub struct AlbumsPageHandler {
    _main_window: MainWindow,
    coordinator: EntityListCoordinator<AlbumListProvider>,
}

impl AlbumsPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(main_window: &MainWindow, state_manager: &StateManager) -> Self {
        let main_window_weak = main_window.as_weak();
        let state_manager_menu = state_manager.clone();
        crate::slint_cb!(
            main_window.global::<ContextMenuCallbacks>(),
            on_get_album_menu_items,
            move |album_models| {
                let Some(main_window) = main_window_weak.upgrade() else {
                    return slint::ModelRc::default();
                };
                build_album_context_menu_items(&main_window, &state_manager_menu, &album_models)
            }
        );

        let main_window_weak = main_window.as_weak();
        let state_manager_action = state_manager.clone();
        crate::slint_cb!(
            main_window.global::<ContextMenuCallbacks>(),
            on_album_action,
            move |album_models, action_id| {
                dispatch_album_context_action(
                    &main_window_weak,
                    &state_manager_action,
                    &album_models,
                    &action_id,
                );
            }
        );

        Self {
            _main_window: main_window.clone_strong(),
            coordinator: EntityListCoordinator::new(main_window, state_manager),
        }
    }
}

impl PageHandler for AlbumsPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn on_show(&self) { self.coordinator.on_show(); }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_hide(&self) { self.coordinator.on_hide(); }
}
