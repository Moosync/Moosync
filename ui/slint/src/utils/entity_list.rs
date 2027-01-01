use std::{
    marker::PhantomData,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use slint::{ComponentHandle, ModelRc, Weak};
use state_manager::StateManager;
use tracing::Instrument;

use crate::{
    MainWindow,
    error::UiError,
    utils::{LazyModel, make_lazy_card_model},
};

const ENTITY_LIST_CACHE_TTL: Duration = Duration::from_secs(60);

#[async_trait::async_trait]
pub trait EntityListProvider: Send + Sync + 'static {
    type Entity: Clone + Send + Sync + 'static;
    type EntityModel: LazyModel + From<Self::Entity> + 'static;

    fn name() -> &'static str;
    fn to_model(entity: Self::Entity) -> Self::EntityModel { entity.into() }
    fn set_models(main_window: &MainWindow, model: ModelRc<Self::EntityModel>);
    fn set_loading(_main_window: &MainWindow, _loading: bool) {}
    fn clear_models(main_window: &MainWindow) {
        Self::set_models(main_window, ModelRc::default());
        Self::set_loading(main_window, false);
    }

    async fn fetch_entities(state_manager: &StateManager) -> Result<Vec<Self::Entity>, UiError>;
}

pub struct EntityListCoordinator<P: EntityListProvider> {
    weak: Weak<MainWindow>,
    state_manager: StateManager,
    cache: Arc<Mutex<Option<(Instant, Vec<P::Entity>)>>>,
    _phantom: PhantomData<P>,
}

impl<P: EntityListProvider> Clone for EntityListCoordinator<P> {
    #[tracing::instrument(level = "debug", skip_all)]
    fn clone(&self) -> Self {
        Self {
            weak: self.weak.clone(),
            state_manager: self.state_manager.clone(),
            cache: Arc::clone(&self.cache),
            _phantom: PhantomData,
        }
    }
}

impl<P: EntityListProvider> EntityListCoordinator<P> {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(main_window: &MainWindow, state_manager: &StateManager) -> Self {
        let cache: Arc<Mutex<Option<(Instant, Vec<P::Entity>)>>> = Arc::new(Mutex::new(None));
        let db = state_manager.get_database();
        let cache_added = Arc::clone(&cache);
        db.on_songs_added.listen(move |_| {
            *cache_added.lock().unwrap() = None;
        });
        let cache_removed = Arc::clone(&cache);
        db.on_songs_removed.listen(move |_| {
            *cache_removed.lock().unwrap() = None;
        });
        let cache_album_updated = Arc::clone(&cache);
        db.on_album_updated.listen(move |_| {
            *cache_album_updated.lock().unwrap() = None;
        });
        let cache_artist_updated = Arc::clone(&cache);
        db.on_artist_updated.listen(move |_| {
            *cache_artist_updated.lock().unwrap() = None;
        });
        Self {
            weak: main_window.as_weak(),
            state_manager: state_manager.clone(),
            cache,
            _phantom: PhantomData,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn invalidate_cache(&self) { *self.cache.lock().unwrap() = None; }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn on_show(&self) {
        tracing::debug!("EntityListCoordinator[{}]: on_show triggered", P::name());
        let cached = {
            let guard = self.cache.lock().unwrap();
            guard
                .as_ref()
                .filter(|(stored_at, _)| stored_at.elapsed() < ENTITY_LIST_CACHE_TTL)
                .map(|(_, entities)| entities.clone())
        };
        if let Some(entities) = cached {
            if let Some(main_window) = self.weak.upgrade() {
                let models: Vec<P::EntityModel> = entities.into_iter().map(P::to_model).collect();
                let model = make_lazy_card_model(&main_window, &self.state_manager, models);
                P::set_models(&main_window, model);
                P::set_loading(&main_window, false);
            }
            return;
        }
        if let Some(main_window) = self.weak.upgrade() {
            P::set_loading(&main_window, true);
        }
        let state_manager = self.state_manager.clone();
        let weak = self.weak.clone();
        let cache = Arc::clone(&self.cache);

        tokio::spawn(
            async move {
                match P::fetch_entities(&state_manager).await {
                    Ok(entities) => {
                        tracing::debug!(
                            "EntityListCoordinator[{}]: fetched {} items",
                            P::name(),
                            entities.len()
                        );
                        *cache.lock().unwrap() = Some((Instant::now(), entities.clone()));
                        let _ = weak.upgrade_in_event_loop(move |main_window| {
                            let models: Vec<P::EntityModel> =
                                entities.into_iter().map(P::to_model).collect();
                            let model = make_lazy_card_model(&main_window, &state_manager, models);
                            P::set_models(&main_window, model);
                            P::set_loading(&main_window, false);
                        });
                    }
                    Err(error) => {
                        tracing::error!(
                            "EntityListCoordinator[{}]: Failed to fetch entity list: {:?}",
                            P::name(),
                            error
                        );
                        let _ = weak.upgrade_in_event_loop(move |main_window| {
                            P::set_loading(&main_window, false);
                        });
                    }
                }
            }
            .in_current_span(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn on_hide(&self) {
        tracing::debug!("EntityListCoordinator[{}]: on_hide clearing UI", P::name());
        if let Some(main_window) = self.weak.upgrade() {
            P::clear_models(&main_window);
        }
    }
}
