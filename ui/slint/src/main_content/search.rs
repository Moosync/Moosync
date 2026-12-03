use std::{
    collections::HashSet,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

static LOCAL_SEARCH_ID: AtomicU64 = AtomicU64::new(0);
static EXT_SEARCH_ID: AtomicU64 = AtomicU64::new(0);

use extensions::ExtensionGroupExt;
use extensions_proto::moosync::types::{
    ExtensionDetail, ExtensionProviderScope, RequestedSearchResultRequest,
};
use futures::StreamExt;
use slint::{ComponentHandle, Model, ModelRc, VecModel, Weak};
use songs_proto::moosync::types::SearchResult as ProtoSearchResult;
use state_manager::StateManager;
use tokio::task::JoinHandle;
use tracing::Instrument;
use types::prelude::{ScopeListExt, SearchResultExt};

use crate::{
    AppCallbacks, MainWindow, SearchPageProps, Theme,
    error::UiError,
    pages::PageHandler,
    utils::{IntoVec, create_search_result},
};

pub struct SearchPageHandler {
    main_window: MainWindow,
    state_manager: StateManager,
    ext_search_task: Arc<Mutex<Option<JoinHandle<()>>>>,
    last_ext_query: Arc<Mutex<Option<String>>>,
}

impl SearchPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(main_window: &MainWindow, state_manager: &StateManager) -> Self {
        Self {
            main_window: main_window.clone_strong(),
            state_manager: state_manager.clone(),
            ext_search_task: Arc::new(Mutex::new(None)),
            last_ext_query: Arc::new(Mutex::new(None)),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn search_local(
        state_manager: &StateManager,
        term: &str,
    ) -> Result<ProtoSearchResult, UiError> {
        let database = state_manager.get_database();
        Ok(database.search_all(term).await?)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn has_account(state_manager: &StateManager, detail: &ExtensionDetail) -> bool {
        let has_account_scope = detail.contains_scope(ExtensionProviderScope::Accounts);
        let Ok(ext) = state_manager
            .get_extension_handler()
            .get_extension(&detail.package_name)
        else {
            return has_account_scope;
        };
        !ext.get_accounts().is_empty() || has_account_scope
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn init_providers(window: &MainWindow, state_manager: &StateManager) {
        let theme = window.global::<Theme>();
        let cache_dir = state_manager.get_cache_dir();
        let props = window.global::<SearchPageProps>();
        let has_query = !props.get_search_query().trim().is_empty();
        let current = props.get_provider_results().into_vec();

        let extension_handler = state_manager.get_extension_handler();
        let search_extensions: Vec<ExtensionDetail> = extension_handler
            .get_installed_extensions()
            .into_iter()
            .filter(|detail| detail.contains_scope(ExtensionProviderScope::Search))
            .collect();

        let mut providers = Vec::with_capacity(search_extensions.len() + 1);

        let find_or_create =
            |package_name: &str, detail: Option<&ExtensionDetail>, has_account: bool| {
                if has_query {
                    if let Some(existing) = current.iter().find(|r| r.extension == package_name) {
                        return existing.clone();
                    }
                }
                create_search_result(
                    ProtoSearchResult::default(),
                    detail,
                    has_account,
                    false,
                    &theme,
                    &cache_dir,
                )
            };

        providers.push(find_or_create("", None, false));

        for detail in search_extensions {
            let has_account = Self::has_account(state_manager, &detail);
            providers.push(find_or_create(
                &detail.package_name,
                Some(&detail),
                has_account,
            ));
        }

        props.set_provider_results(ModelRc::new(VecModel::from(providers)));
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn reset_providers(window: &MainWindow, state_manager: &StateManager, loading: bool) {
        let props = window.global::<SearchPageProps>();
        let mut list = props.get_provider_results().into_vec();

        if list.is_empty() {
            Self::init_providers(window, state_manager);
            list = props.get_provider_results().into_vec();
        }

        for item in list.iter_mut() {
            item.songs = ModelRc::default();
            item.albums = ModelRc::default();
            item.artists = ModelRc::default();
            item.playlists = ModelRc::default();
            item.genres = ModelRc::default();
            item.loading = loading;
        }

        props.set_provider_results(ModelRc::new(VecModel::from(list)));
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn update_provider_result(
        window: &MainWindow,
        cache_dir: &Path,
        res: ProtoSearchResult,
        detail: Option<ExtensionDetail>,
        has_account: bool,
        loading: bool,
    ) {
        let theme = window.global::<Theme>();
        let extension_package = detail
            .as_ref()
            .map(|d| d.package_name.as_str())
            .unwrap_or_default();
        let result_model = create_search_result(
            res,
            detail.as_ref(),
            has_account,
            loading,
            &theme,
            cache_dir,
        );
        let props = window.global::<SearchPageProps>();
        let mut list = props.get_provider_results().into_vec();

        if let Some(position) = list.iter().position(|r| r.extension == extension_package) {
            list[position] = result_model;
        } else {
            list.push(result_model);
        }

        props.set_provider_results(ModelRc::new(VecModel::from(list.clone())));

        let current_tab = props.get_active_tab();
        let has_items_in_tab = |tab: i32| -> bool {
            list.iter().any(|r| match tab {
                0 => r.songs.row_count() > 0,
                1 => r.albums.row_count() > 0,
                2 => r.artists.row_count() > 0,
                3 => r.playlists.row_count() > 0,
                4 => r.genres.row_count() > 0,
                _ => false,
            })
        };

        if !has_items_in_tab(current_tab) {
            for tab in 0..=4 {
                if has_items_in_tab(tab) {
                    props.set_active_tab(tab);
                    break;
                }
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn update_local_result_if_current(
        main_window_weak: &Weak<MainWindow>,
        cache_dir: &Path,
        search_id: u64,
        res: ProtoSearchResult,
    ) {
        let cache_dir = cache_dir.to_path_buf();
        let _ = main_window_weak.upgrade_in_event_loop(move |window| {
            if search_id == LOCAL_SEARCH_ID.load(Ordering::SeqCst) {
                Self::update_provider_result(&window, &cache_dir, res, None, false, false);
            }
        });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn update_extension_result_if_current(
        main_window_weak: &Weak<MainWindow>,
        cache_dir: &Path,
        search_id: u64,
        res: ProtoSearchResult,
        detail: Option<ExtensionDetail>,
        has_account: bool,
    ) {
        let cache_dir = cache_dir.to_path_buf();
        let _ = main_window_weak.upgrade_in_event_loop(move |window| {
            if search_id == EXT_SEARCH_ID.load(Ordering::SeqCst) {
                Self::update_provider_result(&window, &cache_dir, res, detail, has_account, false);
            }
        });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn perform_local_search(
        state_manager: StateManager,
        main_window_weak: Weak<MainWindow>,
        term: String,
    ) {
        let search_id = LOCAL_SEARCH_ID.fetch_add(1, Ordering::SeqCst) + 1;
        tokio::spawn(
            async move {
                let term = term.trim().to_string();
                if term.is_empty() {
                    let sm_ui = state_manager.clone();
                    let _ = main_window_weak.upgrade_in_event_loop(move |window| {
                        Self::reset_providers(&window, &sm_ui, false);
                    });
                    return;
                }

                tracing::debug!("Performing local search for '{}' (id: {})", term, search_id);
                let cache_dir = state_manager.get_cache_dir();
                let local_res = Self::search_local(&state_manager, &term)
                    .await
                    .unwrap_or_else(|e| {
                        tracing::error!("Local search failed for query '{}': {:?}", term, e);
                        ProtoSearchResult::default()
                    });
                Self::update_local_result_if_current(
                    &main_window_weak,
                    &cache_dir,
                    search_id,
                    local_res,
                );
            }
            .instrument(tracing::debug_span!("slint_cb_perform_local_search")),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn cancel_extension_search(
        ext_search_task: &Arc<Mutex<Option<JoinHandle<()>>>>,
        last_ext_query: &Arc<Mutex<Option<String>>>,
    ) {
        EXT_SEARCH_ID.fetch_add(1, Ordering::SeqCst);
        if let Some(handle) = ext_search_task.lock().unwrap().take() {
            handle.abort();
        }
        *last_ext_query.lock().unwrap() = None;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn perform_extension_search(
        state_manager: StateManager,
        main_window_weak: Weak<MainWindow>,
        ext_search_task: Arc<Mutex<Option<JoinHandle<()>>>>,
        last_ext_query: Arc<Mutex<Option<String>>>,
        term: String,
    ) {
        let trimmed = term.trim().to_string();
        Self::cancel_extension_search(&ext_search_task, &last_ext_query);
        if trimmed.is_empty() {
            return;
        }
        *last_ext_query.lock().unwrap() = Some(trimmed.clone());

        let search_id = EXT_SEARCH_ID.fetch_add(1, Ordering::SeqCst) + 1;
        let handle = tokio::spawn(
            async move {
                tracing::debug!(
                    "Performing extension search for '{}' (id: {})",
                    trimmed,
                    search_id
                );

                let sm_ui = state_manager.clone();
                let _ = main_window_weak.upgrade_in_event_loop(move |window| {
                    if search_id == EXT_SEARCH_ID.load(Ordering::SeqCst) {
                        Self::init_providers(&window, &sm_ui);
                        let props = window.global::<SearchPageProps>();
                        let mut list = props.get_provider_results().into_vec();
                        for item in &mut list {
                            if !item.extension.is_empty() {
                                item.loading = true;
                            }
                        }
                        props.set_provider_results(ModelRc::new(VecModel::from(list)));
                    }
                });

                let cache_dir = state_manager.get_cache_dir();
                let extension_handler = state_manager.get_extension_handler();
                let active_extensions = extension_handler
                    .get_extensions_with_scope(ExtensionProviderScope::Search)
                    .await;

                let req = RequestedSearchResultRequest {
                    query: trimmed.clone(),
                };
                let mut active_packages = HashSet::new();
                let mut stream = active_extensions.with(|ext| {
                    let req = req.clone();
                    let detail = ext.get_extension_detail();
                    let has_account = !ext.get_accounts().is_empty()
                        || detail.contains_scope(ExtensionProviderScope::Accounts);
                    async move { (detail, has_account, ext.get_search_result(req).await) }
                        .in_current_span()
                });

                while let Some((detail, has_account, res)) = stream.next().await {
                    active_packages.insert(detail.package_name.clone());
                    let proto = match res {
                        Ok(resp) => {
                            let proto = resp.to_songs_proto();
                            tracing::debug!(
                                "Extension search '{}' ({:?})",
                                detail.package_name,
                                proto
                            );
                            proto
                        }
                        Err(e) => {
                            tracing::error!(
                                "Extension search failed for '{}' ({:?}): {:?}",
                                detail.package_name,
                                trimmed,
                                e
                            );
                            ProtoSearchResult::default()
                        }
                    };
                    Self::update_extension_result_if_current(
                        &main_window_weak,
                        &cache_dir,
                        search_id,
                        proto,
                        Some(detail),
                        has_account,
                    );
                }

                for detail in extension_handler.get_installed_extensions() {
                    let is_search = detail.contains_scope(ExtensionProviderScope::Search);
                    if is_search && !active_packages.contains(&detail.package_name) {
                        let has_account = Self::has_account(&state_manager, &detail);
                        Self::update_extension_result_if_current(
                            &main_window_weak,
                            &cache_dir,
                            search_id,
                            ProtoSearchResult::default(),
                            Some(detail),
                            has_account,
                        );
                    }
                }
            }
            .instrument(tracing::debug_span!("slint_cb_perform_extension_search")),
        );
        *ext_search_task.lock().unwrap() = Some(handle);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn setup_callbacks(&self) {
        let state_manager = self.state_manager.clone();
        let main_window_weak = self.main_window.as_weak();
        let ext_search_task = self.ext_search_task.clone();
        let last_ext_query = self.last_ext_query.clone();
        crate::slint_cb!(
            self.main_window.global::<AppCallbacks>(),
            on_search_term_changed,
            move |term| {
                if let Some(window) = main_window_weak.upgrade() {
                    let props = window.global::<SearchPageProps>();
                    if props.get_search_query() != term {
                        props.set_search_query(term.clone());
                    }
                }
                if term.trim().is_empty() {
                    LOCAL_SEARCH_ID.fetch_add(1, Ordering::SeqCst);
                    Self::cancel_extension_search(&ext_search_task, &last_ext_query);
                    if let Some(window) = main_window_weak.upgrade() {
                        Self::reset_providers(&window, &state_manager, false);
                    }
                    return;
                }
                Self::perform_local_search(
                    state_manager.clone(),
                    main_window_weak.clone(),
                    term.to_string(),
                );
            }
        );

        let state_manager = self.state_manager.clone();
        let main_window_weak = self.main_window.as_weak();
        let ext_search_task = self.ext_search_task.clone();
        let last_ext_query = self.last_ext_query.clone();
        crate::slint_cb!(
            self.main_window.global::<AppCallbacks>(),
            on_search_submitted,
            move |term| {
                if let Some(window) = main_window_weak.upgrade() {
                    let props = window.global::<SearchPageProps>();
                    if props.get_search_query() != term {
                        props.set_search_query(term.clone());
                    }
                }
                Self::perform_local_search(
                    state_manager.clone(),
                    main_window_weak.clone(),
                    term.to_string(),
                );
                Self::perform_extension_search(
                    state_manager.clone(),
                    main_window_weak.clone(),
                    ext_search_task.clone(),
                    last_ext_query.clone(),
                    term.to_string(),
                );
            }
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn setup_accounts_listener(&self) {
        let state_manager = self.state_manager.clone();
        let main_window_weak = self.main_window.as_weak();
        let ext_search_task = self.ext_search_task.clone();
        let last_ext_query = self.last_ext_query.clone();
        tokio::spawn(
            async move {
                let extension_handler = state_manager.get_extension_handler();
                let _cancel = extension_handler.on_accounts_updated.listen({
                    let main_window_weak = main_window_weak.clone();
                    let sm = state_manager.clone();
                    move |_| {
                        let sm = sm.clone();
                        let ext_search_task = ext_search_task.clone();
                        let last_ext_query = last_ext_query.clone();
                        let _ = main_window_weak.upgrade_in_event_loop(move |window| {
                            let query = window.global::<SearchPageProps>().get_search_query();
                            if !query.trim().is_empty() {
                                Self::perform_extension_search(
                                    sm,
                                    window.as_weak(),
                                    ext_search_task,
                                    last_ext_query,
                                    query.to_string(),
                                );
                            }
                        });
                    }
                });
            }
            .in_current_span(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn setup_extensions_listener(&self) {
        let state_manager = self.state_manager.clone();
        let main_window_weak = self.main_window.as_weak();
        tokio::spawn(
            async move {
                let extension_handler = state_manager.get_extension_handler();
                let _cancel = extension_handler.on_extensions_updated.listen({
                    let main_window_weak = main_window_weak.clone();
                    let sm_ui = state_manager.clone();
                    move |_| {
                        let sm_ui = sm_ui.clone();
                        let _ = main_window_weak.upgrade_in_event_loop(move |window| {
                            Self::init_providers(&window, &sm_ui);
                        });
                    }
                });
            }
            .in_current_span(),
        );
    }
}

impl PageHandler for SearchPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn initialize(&self) {
        Self::init_providers(&self.main_window, &self.state_manager);
        self.setup_callbacks();
        self.setup_accounts_listener();
        self.setup_extensions_listener();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_show(&self) {
        Self::init_providers(&self.main_window, &self.state_manager);
        let query = self
            .main_window
            .global::<SearchPageProps>()
            .get_search_query()
            .trim()
            .to_string();
        if !query.is_empty() && self.last_ext_query.lock().unwrap().as_deref() != Some(&query) {
            Self::perform_extension_search(
                self.state_manager.clone(),
                self.main_window.as_weak(),
                self.ext_search_task.clone(),
                self.last_ext_query.clone(),
                query,
            );
        }
    }
}
