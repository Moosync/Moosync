use slint::{ComponentHandle, ModelRc};
use songs_proto::moosync::types::{Artist, GetSongOptions};
use state_manager::StateManager;

use crate::{
    ArtistModel, ArtistsPageProps, ContextMenuCallbacks, MainWindow,
    error::UiError,
    main_content::playlists::extract_first_song_cover,
    pages::PageHandler,
    utils::{
        EntityListCoordinator, EntityListProvider, build_artist_context_menu_items,
        dispatch_artist_context_action, is_usable_cover_path,
    },
};

pub struct ArtistListProvider;

#[async_trait::async_trait]
impl EntityListProvider for ArtistListProvider {
    type Entity = Artist;
    type EntityModel = ArtistModel;

    #[tracing::instrument(level = "debug", skip_all)]
    fn name() -> &'static str { "Artists" }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_models(main_window: &MainWindow, model: ModelRc<ArtistModel>) {
        main_window.global::<ArtistsPageProps>().set_artists(model);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_entities(state_manager: &StateManager) -> Result<Vec<Artist>, UiError> {
        tracing::debug!("Fetching artists from database");
        let database = state_manager.get_database();
        let mut artists = database.get_artists(Artist::default(), false).await?;
        for artist in &mut artists {
            let has_cover = artist
                .artist_coverpath
                .as_deref()
                .is_some_and(is_usable_cover_path);
            if !has_cover {
                let options = GetSongOptions {
                    artist: Some(artist.clone()),
                    ..Default::default()
                };
                match database.get_songs_by_options(options).await {
                    Ok(songs) => {
                        if let Some(cover) = extract_first_song_cover(&songs) {
                            artist.artist_coverpath = Some(cover);
                        }
                    }
                    Err(error) => {
                        tracing::debug!(
                            "Failed to load songs for artist cover fallback '{:?}': {:?}",
                            artist.artist_name,
                            error
                        );
                    }
                }
            }
        }
        Ok(artists)
    }
}

pub struct ArtistsPageHandler {
    _main_window: MainWindow,
    coordinator: EntityListCoordinator<ArtistListProvider>,
}

impl ArtistsPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(main_window: &MainWindow, state_manager: &StateManager) -> Self {
        let main_window_weak = main_window.as_weak();
        let state_manager_menu = state_manager.clone();
        crate::slint_cb!(
            main_window.global::<ContextMenuCallbacks>(),
            on_get_artist_menu_items,
            move |artist_models| {
                let Some(main_window) = main_window_weak.upgrade() else {
                    return slint::ModelRc::default();
                };
                build_artist_context_menu_items(&main_window, &state_manager_menu, &artist_models)
            }
        );

        let main_window_weak = main_window.as_weak();
        let state_manager_action = state_manager.clone();
        crate::slint_cb!(
            main_window.global::<ContextMenuCallbacks>(),
            on_artist_action,
            move |artist_models, action_id| {
                dispatch_artist_context_action(
                    &main_window_weak,
                    &state_manager_action,
                    &artist_models,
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

impl PageHandler for ArtistsPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn on_show(&self) { self.coordinator.on_show(); }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_hide(&self) { self.coordinator.on_hide(); }
}
