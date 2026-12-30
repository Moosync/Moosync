use std::{
    collections::{HashMap, HashSet},
    marker::PhantomData,
    sync::{Arc, Mutex},
    time::Duration,
};

use extensions::{Extension, ExtensionGroupExt, ExtensionHandler};
use extensions_proto::moosync::types::{ExtensionDetail, ExtensionProviderScope};
use futures::StreamExt;
use slint::{ComponentHandle, ModelRc, VecModel, Weak};
use songs_proto::moosync::types::Song;
use state_manager::StateManager;
use tracing::Instrument;
use types::prelude::SongsExt;

use crate::{
    ExtensionProviderItem, MainWindow, SongDetailAction, SongModel,
    error::UiError,
    utils::{IntoVec, make_lazy_song_model},
};

#[derive(Debug, Default, Clone)]
pub struct ExtensionPaginationState {
    pub next_page_token: Option<String>,
    pub has_more: bool,
    pub is_loading: bool,
}

type ExtensionPageFetchResult = Result<(Vec<Song>, Option<String>), UiError>;
type ExtensionPageBatchItem = (ExtensionDetail, ExtensionPageFetchResult);

#[derive(Debug, Default)]
pub struct ExtensionPaginationManager {
    extensions: HashMap<String, ExtensionPaginationState>,
}

impl ExtensionPaginationManager {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn reset(&mut self) { self.extensions.clear(); }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn register_extension(&mut self, package_name: &str) {
        self.extensions.insert(
            package_name.to_string(),
            ExtensionPaginationState {
                next_page_token: None,
                has_more: true,
                is_loading: true,
            },
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn update_after_fetch(&mut self, package_name: &str, next_page_token: Option<String>) {
        let has_more = next_page_token.as_ref().is_some_and(|t| !t.is_empty());
        self.extensions.insert(
            package_name.to_string(),
            ExtensionPaginationState {
                next_page_token,
                has_more,
                is_loading: false,
            },
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn load_more(&mut self) -> Vec<(String, Option<String>)> {
        let mut to_load = Vec::new();
        for (pkg, state) in self.extensions.iter_mut() {
            if state.has_more && !state.is_loading {
                state.is_loading = true;
                to_load.push((pkg.clone(), state.next_page_token.clone()));
            }
        }
        to_load
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn mark_error(&mut self, package_name: &str) {
        if let Some(state) = self.extensions.get_mut(package_name) {
            state.is_loading = false;
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn contains_extension(&self, package_name: &str) -> bool {
        self.extensions.contains_key(package_name)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn remove_extension(&mut self, package_name: &str) { self.extensions.remove(package_name); }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_any_loading(&self) -> bool { self.extensions.values().any(|state| state.is_loading) }
}

#[async_trait::async_trait]
pub trait EntitySongProvider: Clone + Send + Sync + 'static {
    type Entity: Clone + Send + Sync + 'static;

    fn extension_scope() -> Option<ExtensionProviderScope> { None }
    fn auto_enable_extensions_when_unmatched() -> bool { false }
    fn get_entity(main_window: &MainWindow) -> (Self::Entity, String);
    fn get_songs(_main_window: &MainWindow) -> Vec<SongModel> { Vec::new() }
    fn set_songs(main_window: &MainWindow, model: ModelRc<SongModel>);
    fn get_extensions(_main_window: &MainWindow) -> ModelRc<ExtensionProviderItem> {
        ModelRc::default()
    }
    fn set_extensions(_main_window: &MainWindow, _extensions: ModelRc<ExtensionProviderItem>) {}
    fn set_loading(_main_window: &MainWindow, _loading: bool) {}
    fn update_entity_cover_if_missing(
        _main_window: &MainWindow,
        _state_manager: &StateManager,
        _resolved: &Self::Entity,
    ) {
    }
    fn update_extensions_enabled(main_window: &MainWindow, package_name: &str, enabled: bool) {
        let extensions = Self::get_extensions(main_window).into_vec();
        let updated = update_provider_list_enabled(&extensions, package_name, enabled);
        Self::set_extensions(main_window, ModelRc::new(VecModel::from(updated)));
    }
    fn clear_ui(main_window: &MainWindow) {
        Self::set_songs(main_window, ModelRc::default());
        Self::set_extensions(main_window, ModelRc::default());
        Self::set_loading(main_window, false);
    }

    async fn fetch_local_songs(
        state_manager: &StateManager,
        entity: Self::Entity,
    ) -> Result<Vec<Song>, UiError>;

    async fn resolve_entity_for_extension(
        _ext: &Extension,
        entity: Self::Entity,
    ) -> Result<Option<Self::Entity>, UiError> {
        Ok(Some(entity))
    }

    async fn fetch_extension_songs(
        _ext: &Extension,
        _entity: Self::Entity,
        _page_token: Option<String>,
    ) -> Result<(Vec<Song>, Option<String>), UiError> {
        Ok((Vec::new(), None))
    }
}

#[derive(Clone)]
pub struct EntityContentCoordinator<P: EntitySongProvider> {
    weak: Weak<MainWindow>,
    state_manager: StateManager,
    pagination: Arc<Mutex<ExtensionPaginationManager>>,
    resolved_entities: Arc<Mutex<HashMap<String, P::Entity>>>,
    _phantom: PhantomData<P>,
}

impl<P: EntitySongProvider> EntityContentCoordinator<P> {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(main_window: &MainWindow, state_manager: &StateManager) -> Self {
        Self {
            weak: main_window.as_weak(),
            state_manager: state_manager.clone(),
            pagination: Arc::new(Mutex::new(ExtensionPaginationManager::default())),
            resolved_entities: Arc::new(Mutex::new(HashMap::new())),
            _phantom: PhantomData,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn disable_extension_in_ui(
        main_window: &MainWindow,
        state_manager: StateManager,
        package_name: &str,
    ) {
        P::update_extensions_enabled(main_window, package_name, false);
        let current = P::get_songs(main_window);
        let filtered: Vec<SongModel> = current
            .into_iter()
            .filter(|s| s.extension != package_name)
            .collect();
        let model = make_lazy_song_model(main_window, &state_manager, filtered);
        P::set_songs(main_window, model);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn on_toggle_extension(&self, package_name: String, enabled: bool) {
        if !enabled {
            let is_loading = {
                let mut pagination = self.pagination.lock().unwrap();
                pagination.remove_extension(&package_name);
                pagination.is_any_loading()
            };
            let state_manager = self.state_manager.clone();
            let _ = self.weak.upgrade_in_event_loop(move |main_window| {
                Self::disable_extension_in_ui(&main_window, state_manager, &package_name);
                P::set_loading(&main_window, is_loading);
            });
            return;
        }

        let Some(main_window) = self.weak.upgrade() else {
            return;
        };
        P::update_extensions_enabled(&main_window, &package_name, true);
        let (entity, _) = P::get_entity(&main_window);
        let enabled_packages: HashSet<String> = P::get_extensions(&main_window)
            .into_vec()
            .into_iter()
            .filter(|p| p.enabled)
            .map(|p| p.id.to_string())
            .collect();

        let coordinator = self.clone();
        tokio::spawn(
            async move {
                if enabled_packages.is_empty() {
                    let _ = coordinator.weak.upgrade_in_event_loop(move |main_window| {
                        P::set_loading(&main_window, false);
                    });
                    return;
                }

                coordinator
                    .fetch_enabled_extension_songs(entity, enabled_packages)
                    .await;
            }
            .in_current_span(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn fetch_enabled_extension_songs(
        &self,
        entity: P::Entity,
        enabled_packages: HashSet<String>,
    ) {
        let Some(scope) = P::extension_scope() else {
            return;
        };
        if enabled_packages.is_empty() {
            return;
        }

        let active_exts = self
            .state_manager
            .get_extension_handler()
            .get_extensions_with_scope(scope)
            .await;

        let pagination = self.pagination.clone();
        let resolved_entities = self.resolved_entities.clone();
        let weak = self.weak.clone();
        let mut any_started = false;
        let mut stream = active_exts.with(|ext| {
            let pkg = ext.get_package_name().to_string();
            let should_fetch = {
                let mut guard = pagination.lock().unwrap();
                if enabled_packages.contains(&pkg) && !guard.contains_extension(&pkg) {
                    guard.register_extension(&pkg);
                    true
                } else {
                    false
                }
            };
            let entity = entity.clone();
            let weak = weak.clone();
            let resolved_entities = resolved_entities.clone();
            async move {
                if !should_fetch {
                    return None;
                }
                let _ = weak.upgrade_in_event_loop(move |window| {
                    P::set_loading(&window, true);
                });
                let detail = ext.get_extension_detail();
                let resolved_entity = match P::resolve_entity_for_extension(&ext, entity).await {
                    Ok(Some(resolved)) => {
                        resolved_entities
                            .lock()
                            .unwrap()
                            .insert(detail.package_name.clone(), resolved.clone());
                        resolved
                    }
                    Ok(None) => return Some((detail, Ok((Vec::new(), None)), None)),
                    Err(error) => return Some((detail, Err(error), None)),
                };
                let result = P::fetch_extension_songs(&ext, resolved_entity.clone(), None).await;
                Some((detail, result, Some(resolved_entity)))
            }
            .in_current_span()
        });

        let state_manager = self.state_manager.clone();

        while let Some(item) = stream.next().await {
            if let Some((detail, result, resolved_entity)) = item {
                any_started = true;
                match result {
                    Ok((songs, next_token)) => {
                        let pagination = pagination.clone();
                        let package_name = detail.package_name.clone();
                        let state_manager_ui = state_manager.clone();
                        let _ = weak.upgrade_in_event_loop(move |window| {
                            if let Some(resolved) = resolved_entity.as_ref() {
                                P::update_entity_cover_if_missing(
                                    &window,
                                    &state_manager_ui,
                                    resolved,
                                );
                            }
                            let is_loading = {
                                let mut guard = pagination.lock().unwrap();
                                if !guard.contains_extension(&package_name) {
                                    return;
                                }
                                guard.update_after_fetch(&package_name, next_token);
                                guard.is_any_loading()
                            };

                            let mut current = P::get_songs(&window);
                            append_deduplicated_songs(
                                &mut current,
                                map_songs_to_models(songs, Some(&detail)),
                            );
                            let model = make_lazy_song_model(&window, &state_manager_ui, current);
                            P::set_songs(&window, model);
                            P::set_loading(&window, is_loading);
                        });
                    }
                    Err(error) => {
                        tracing::error!(
                            "Failed to fetch songs from extension {}: {:?}",
                            detail.package_name,
                            error
                        );
                        let is_loading = {
                            let mut guard = pagination.lock().unwrap();
                            guard.remove_extension(&detail.package_name);
                            guard.is_any_loading()
                        };
                        let package_name = detail.package_name;
                        let _ = weak.upgrade_in_event_loop(move |window| {
                            P::update_extensions_enabled(&window, &package_name, false);
                            P::set_loading(&window, is_loading);
                        });
                    }
                }
            }
        }
        if !any_started {
            let is_loading = pagination.lock().unwrap().is_any_loading();
            let _ = weak.upgrade_in_event_loop(move |window| {
                P::set_loading(&window, is_loading);
            });
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_extension_page_batch(
        state_manager: &StateManager,
        scope: ExtensionProviderScope,
        entity: P::Entity,
        resolved_entities: &Arc<Mutex<HashMap<String, P::Entity>>>,
        extensions_to_fetch: &HashMap<String, Option<String>>,
    ) -> Vec<ExtensionPageBatchItem> {
        let active_exts = state_manager
            .get_extension_handler()
            .get_extensions_with_scope(scope)
            .await;

        let mut stream = active_exts.with(|ext| {
            let pkg = ext.get_package_name();
            let target_entity = resolved_entities
                .lock()
                .unwrap()
                .get(pkg)
                .cloned()
                .unwrap_or_else(|| entity.clone());
            let page_token = extensions_to_fetch.get(pkg).cloned();
            async move {
                let page_token = page_token?;
                let detail = ext.get_extension_detail();
                let result = P::fetch_extension_songs(&ext, target_entity, page_token).await;
                Some((detail, result))
            }
            .in_current_span()
        });

        let mut results = Vec::new();
        while let Some(item) = stream.next().await {
            if let Some(entry) = item {
                results.push(entry);
            }
        }
        results
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn apply_fetched_page_to_ui(
        weak: &Weak<MainWindow>,
        state_manager: &StateManager,
        pagination: &Arc<Mutex<ExtensionPaginationManager>>,
        detail: ExtensionDetail,
        songs: Vec<Song>,
        next_token: Option<String>,
    ) {
        let pagination = pagination.clone();
        let package_name = detail.package_name.clone();
        let state_manager_ui = state_manager.clone();
        let _ = weak.upgrade_in_event_loop(move |window| {
            let is_loading = {
                let mut guard = pagination.lock().unwrap();
                if !guard.contains_extension(&package_name) {
                    return;
                }
                guard.update_after_fetch(&package_name, next_token);
                guard.is_any_loading()
            };

            let mut current = P::get_songs(&window);
            append_deduplicated_songs(&mut current, map_songs_to_models(songs, Some(&detail)));
            let model = make_lazy_song_model(&window, &state_manager_ui, current);
            P::set_songs(&window, model);
            P::set_loading(&window, is_loading);
        });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn on_load_more_songs(&self) {
        let Some(scope) = P::extension_scope() else {
            return;
        };
        let extensions_to_fetch: HashMap<String, Option<String>> = self
            .pagination
            .lock()
            .unwrap()
            .load_more()
            .into_iter()
            .collect();
        if extensions_to_fetch.is_empty() {
            return;
        }

        let Some(main_window) = self.weak.upgrade() else {
            return;
        };
        P::set_loading(&main_window, true);
        let (entity, _) = P::get_entity(&main_window);

        let state_manager = self.state_manager.clone();
        let weak = self.weak.clone();
        let pagination = self.pagination.clone();
        let resolved_entities = self.resolved_entities.clone();

        tokio::spawn(
            async move {
                let results = Self::fetch_extension_page_batch(
                    &state_manager,
                    scope,
                    entity,
                    &resolved_entities,
                    &extensions_to_fetch,
                )
                .await;

                for (detail, result) in results {
                    match result {
                        Ok((songs, next_token)) => {
                            Self::apply_fetched_page_to_ui(
                                &weak,
                                &state_manager,
                                &pagination,
                                detail,
                                songs,
                                next_token,
                            );
                        }
                        Err(error) => {
                            tracing::error!(
                                "Failed to fetch more songs from extension {}: {:?}",
                                detail.package_name,
                                error
                            );
                            let is_loading = {
                                let mut guard = pagination.lock().unwrap();
                                guard.mark_error(&detail.package_name);
                                guard.is_any_loading()
                            };
                            let _ = weak.upgrade_in_event_loop(move |window| {
                                P::set_loading(&window, is_loading);
                            });
                        }
                    }
                }
            }
            .in_current_span(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn play_or_queue_all(&self, action: SongDetailAction, initial_songs: Vec<Song>) -> bool {
        let Some(main_window) = self.weak.upgrade() else {
            return false;
        };
        let current_count = P::get_songs(&main_window).len();
        if initial_songs.is_empty() || initial_songs.len() < current_count {
            return false;
        }

        let (entity, _) = P::get_entity(&main_window);
        let state_manager = self.state_manager.clone();
        let weak = self.weak.clone();
        let pagination = self.pagination.clone();
        let resolved_entities = self.resolved_entities.clone();

        tokio::spawn(
            async move {
                let mut seen_ids: HashSet<String> = initial_songs
                    .iter()
                    .filter_map(|s| s.get_id().map(|id| id.into_owned()))
                    .collect();

                let origin = weak
                    .upgrade()
                    .map(|window| {
                        crate::playback_origin_for_page(
                            window.global::<crate::AppProps>().get_active_page(),
                        )
                    })
                    .unwrap_or("playlist");
                let queue = state_manager.get_player_handler();
                match action {
                    SongDetailAction::Play => {
                        queue.player_data.set_playback_origin(origin);
                        queue.play_now(initial_songs).await;
                    }
                    SongDetailAction::AddToQueue => {
                        let count = initial_songs.len();
                        queue.add_to_queue(initial_songs).await;
                        if count > 0 {
                            let msg = if count == 1 {
                                "Added 1 song to queue".to_string()
                            } else {
                                format!("Added {count} songs to queue")
                            };
                            crate::show_toast(&weak, msg);
                        }
                    }
                }

                let Some(scope) = P::extension_scope() else {
                    return;
                };

                loop {
                    let (extensions_to_fetch, any_loading): (
                        HashMap<String, Option<String>>,
                        bool,
                    ) = {
                        let mut guard = pagination.lock().unwrap();
                        let to_fetch: HashMap<String, Option<String>> =
                            guard.load_more().into_iter().collect();
                        let loading = guard.is_any_loading();
                        (to_fetch, loading)
                    };

                    if extensions_to_fetch.is_empty() {
                        if !any_loading {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }

                    let _ = weak.upgrade_in_event_loop(|window| {
                        P::set_loading(&window, true);
                    });

                    let results = Self::fetch_extension_page_batch(
                        &state_manager,
                        scope,
                        entity.clone(),
                        &resolved_entities,
                        &extensions_to_fetch,
                    )
                    .await;

                    if results.is_empty() {
                        break;
                    }

                    for (detail, result) in results {
                        match result {
                            Ok((songs, next_token)) => {
                                let to_enqueue: Vec<Song> = songs
                                    .iter()
                                    .filter(|s| {
                                        let Some(id) = s.get_id() else {
                                            return true;
                                        };
                                        seen_ids.insert(id.into_owned())
                                    })
                                    .cloned()
                                    .collect();
                                Self::apply_fetched_page_to_ui(
                                    &weak,
                                    &state_manager,
                                    &pagination,
                                    detail,
                                    songs,
                                    next_token,
                                );
                                if !to_enqueue.is_empty() {
                                    queue.add_to_queue(to_enqueue).await;
                                }
                            }
                            Err(error) => {
                                tracing::error!(
                                    "Failed to fetch next page for play all from {}: {:?}",
                                    detail.package_name,
                                    error
                                );
                                let is_loading = {
                                    let mut guard = pagination.lock().unwrap();
                                    guard.mark_error(&detail.package_name);
                                    guard.is_any_loading()
                                };
                                let _ = weak.upgrade_in_event_loop(move |window| {
                                    P::set_loading(&window, is_loading);
                                });
                            }
                        }
                    }
                }
            }
            .in_current_span(),
        );

        true
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn on_show(&self) {
        self.pagination.lock().unwrap().reset();
        self.resolved_entities.lock().unwrap().clear();

        let Some(main_window) = self.weak.upgrade() else {
            return;
        };
        let (entity, extension) = P::get_entity(&main_window);
        P::set_loading(
            &main_window,
            !extension.is_empty() || P::auto_enable_extensions_when_unmatched(),
        );

        let state_manager = self.state_manager.clone();
        let weak = self.weak.clone();
        let coordinator = self.clone();

        tokio::spawn(
            async move {
                let ext_handler = state_manager.get_extension_handler();
                let providers = fetch_scope_providers_with_fallback(
                    &ext_handler,
                    P::extension_scope(),
                    &extension,
                    P::auto_enable_extensions_when_unmatched(),
                )
                .await;

                let providers_for_ui = providers.clone();
                let _ = weak.upgrade_in_event_loop(move |main_window| {
                    P::set_extensions(&main_window, ModelRc::new(VecModel::from(providers_for_ui)));
                });

                if let Ok(songs) = P::fetch_local_songs(&state_manager, entity.clone()).await {
                    let _ = weak.upgrade_in_event_loop(move |main_window| {
                        let song_models = map_songs_to_models(songs, None);
                        let model = make_lazy_song_model(&main_window, &state_manager, song_models);
                        P::set_songs(&main_window, model);
                    });
                }

                let enabled_packages: HashSet<String> = providers
                    .into_iter()
                    .filter(|p| p.enabled)
                    .map(|p| p.id.to_string())
                    .collect();

                if enabled_packages.is_empty() {
                    let _ = coordinator.weak.upgrade_in_event_loop(move |main_window| {
                        P::set_loading(&main_window, false);
                    });
                    return;
                }

                coordinator
                    .fetch_enabled_extension_songs(entity, enabled_packages)
                    .await;
            }
            .in_current_span(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn on_hide(&self) {
        self.pagination.lock().unwrap().reset();
        self.resolved_entities.lock().unwrap().clear();
        if let Some(main_window) = self.weak.upgrade() {
            P::clear_ui(&main_window);
        }
    }
}

/// Appends `incoming` songs into `existing`, skipping tracks whose ID or
/// normalized `(title, primary_artist)` already exists.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn append_deduplicated_songs(existing: &mut Vec<SongModel>, incoming: Vec<SongModel>) {
    let mut seen_ids: HashSet<String> = existing
        .iter()
        .filter(|song| !song.id.is_empty())
        .map(|song| song.id.to_string())
        .collect();
    let mut seen_keys: HashSet<(String, String)> = existing
        .iter()
        .filter(|song| !song.title.trim().is_empty())
        .map(song_dedup_key)
        .collect();

    for song in incoming {
        let id = song.id.to_string();
        let has_id = !id.is_empty();
        let key = song_dedup_key(&song);
        let has_title = !key.0.is_empty();

        let dup_id = has_id && seen_ids.contains(&id);
        let dup_key = has_title && seen_keys.contains(&key);
        if !dup_id && !dup_key {
            if has_id {
                seen_ids.insert(id);
            }
            if has_title {
                seen_keys.insert(key);
            }
            existing.push(song);
        }
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn song_dedup_key(song: &SongModel) -> (String, String) {
    let title = song.title.trim().to_ascii_lowercase();
    let primary_artist = song
        .artists_str
        .split(',')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    (title, primary_artist)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn map_songs_to_models(
    songs: Vec<Song>,
    detail: Option<&ExtensionDetail>,
) -> Vec<SongModel> {
    let pkg = detail.map(|d| d.package_name.as_str()).unwrap_or_default();
    songs
        .into_iter()
        .map(|mut s| {
            if !pkg.is_empty() {
                if let Some(inner) = s.song.as_mut() {
                    if inner.extension.is_none() {
                        inner.extension = Some(pkg.to_string());
                    }
                }
            }
            SongModel::from(s)
        })
        .collect()
}

#[cfg(test)]
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) async fn fetch_scope_providers(
    ext_handler: &ExtensionHandler,
    scope: Option<ExtensionProviderScope>,
    current_extension: &str,
) -> Vec<ExtensionProviderItem> {
    fetch_scope_providers_with_fallback(ext_handler, scope, current_extension, false).await
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) async fn fetch_scope_providers_with_fallback(
    ext_handler: &ExtensionHandler,
    scope: Option<ExtensionProviderScope>,
    current_extension: &str,
    auto_enable_unmatched: bool,
) -> Vec<ExtensionProviderItem> {
    let Some(scope) = scope else {
        return Vec::new();
    };

    let mut providers: Vec<ExtensionProviderItem> = ext_handler
        .get_extensions_with_scope(scope)
        .await
        .with(|ext| {
            async move {
                let detail = ext.get_extension_detail();
                let enabled =
                    !current_extension.is_empty() && current_extension == detail.package_name;
                ExtensionProviderItem {
                    id: detail.package_name.into(),
                    name: detail.name.into(),
                    enabled,
                }
            }
            .in_current_span()
        })
        .collect()
        .await;

    let any_matched = providers.iter().any(|provider| provider.enabled);
    if !any_matched && auto_enable_unmatched {
        for provider in &mut providers {
            provider.enabled = true;
        }
    }

    providers
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn update_provider_list_enabled(
    providers: &[ExtensionProviderItem],
    package_name: &str,
    enabled: bool,
) -> Vec<ExtensionProviderItem> {
    providers
        .iter()
        .cloned()
        .map(|mut p| {
            if p.id == package_name {
                p.enabled = enabled;
            }
            p
        })
        .collect()
}
