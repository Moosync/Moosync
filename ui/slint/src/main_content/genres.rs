use futures::StreamExt;
use slint::{ComponentHandle, ModelRc};
use songs_proto::moosync::types::{Genre, GetSongOptions};
use state_manager::StateManager;
use tracing::Instrument;

use crate::{
    ContextMenuCallbacks, GenreModel, GenresPageProps, MainWindow,
    error::UiError,
    main_content::playlists::{extract_first_song_cover, extract_song_covers},
    pages::PageHandler,
    utils::{
        EntityListCoordinator, EntityListProvider, build_genre_context_menu_items,
        dispatch_genre_context_action, generate_collage_image,
    },
};

#[derive(Clone, Debug)]
pub struct GenreWithCover {
    pub genre: Genre,
    pub cover_path: Option<String>,
}

impl From<Genre> for GenreWithCover {
    #[tracing::instrument(level = "debug", skip_all)]
    fn from(genre: Genre) -> Self {
        Self {
            genre,
            cover_path: None,
        }
    }
}

impl From<GenreWithCover> for GenreModel {
    #[tracing::instrument(level = "debug", skip_all)]
    fn from(value: GenreWithCover) -> Self {
        let mut model = GenreModel::from(value.genre);
        model.coverPathUrl = value.cover_path.unwrap_or_default().into();
        model
    }
}

pub struct GenreListProvider;

#[async_trait::async_trait]
impl EntityListProvider for GenreListProvider {
    type Entity = GenreWithCover;
    type EntityModel = GenreModel;

    #[tracing::instrument(level = "debug", skip_all)]
    fn name() -> &'static str { "Genres" }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_models(main_window: &MainWindow, model: ModelRc<GenreModel>) {
        main_window.global::<GenresPageProps>().set_genres(model);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_entities(state_manager: &StateManager) -> Result<Vec<GenreWithCover>, UiError> {
        tracing::debug!("Fetching genres from database");
        let database = state_manager.get_database();
        let cache_dir = state_manager.get_cache_dir();
        let genres = database.get_genres(Genre::default(), false).await?;
        let results = futures::stream::iter(genres)
            .map(|genre| {
                let database = database.clone();
                let cache_dir = cache_dir.clone();
                async move {
                    let options = GetSongOptions {
                        genre: Some(genre.clone()),
                        ..Default::default()
                    };
                    let cover_path = match database.get_songs_by_options(options).await {
                        Ok(songs) => {
                            let covers = extract_song_covers(&songs, 4);
                            if let Some(collage) = generate_collage_image(&covers, &cache_dir).await
                            {
                                Some(collage.to_string_lossy().to_string())
                            } else {
                                extract_first_song_cover(&songs)
                            }
                        }
                        Err(error) => {
                            tracing::debug!(
                                "Failed to load songs for genre cover '{:?}': {:?}",
                                genre.genre_name,
                                error
                            );
                            None
                        }
                    };
                    GenreWithCover { genre, cover_path }
                }
                .in_current_span()
            })
            .buffer_unordered(6)
            .collect::<Vec<_>>()
            .await;
        Ok(results)
    }
}

pub struct GenresPageHandler {
    _main_window: MainWindow,
    coordinator: EntityListCoordinator<GenreListProvider>,
}

impl GenresPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(main_window: &MainWindow, state_manager: &StateManager) -> Self {
        let main_window_weak = main_window.as_weak();
        let state_manager_menu = state_manager.clone();
        crate::slint_cb!(
            main_window.global::<ContextMenuCallbacks>(),
            on_get_genre_menu_items,
            move |genre_models| {
                let Some(main_window) = main_window_weak.upgrade() else {
                    return slint::ModelRc::default();
                };
                build_genre_context_menu_items(&main_window, &state_manager_menu, &genre_models)
            }
        );

        let main_window_weak = main_window.as_weak();
        let state_manager_action = state_manager.clone();
        crate::slint_cb!(
            main_window.global::<ContextMenuCallbacks>(),
            on_genre_action,
            move |genre_models, action_id| {
                dispatch_genre_context_action(
                    &main_window_weak,
                    &state_manager_action,
                    &genre_models,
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

impl PageHandler for GenresPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn on_show(&self) { self.coordinator.on_show(); }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_hide(&self) { self.coordinator.on_hide(); }
}
