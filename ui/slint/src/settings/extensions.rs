use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use extensions::{ExtensionInfo, ExtensionInstallProgress, ExtensionInstallStage, SignatureStatus};
use extensions_proto::moosync::types::ExtensionManifest;
use preferences::keys::{
    EXTENSION_REGISTRIES, PreferenceItemExt, RECOMMENDATION_ENGINE_MODE,
    RECOMMENDATION_EXPLORATION_RATIO, RECOMMENDATION_LANGUAGE_MODE,
    RECOMMENDATION_ONLINE_DISCOVERY, RECOMMENDATION_PREFERRED_GENRES,
    RECOMMENDATION_PREFERRED_LANGUAGES, RECOMMENDATION_VIBE,
};
use preferences_proto::moosync::types::PreferenceItem as ProtoPreferenceItem;
use recommendations::TASTE_EXPLORER_PACKAGE;
use slint::{ComponentHandle, Model, ModelRc, VecModel, invoke_from_event_loop};
use state_manager::StateManager;
use tracing::Instrument;
use types::subscription::CancelHandle;

use super::utils::clone_lazy_preferences;
use crate::{
    AppCallbacks, ExtensionDetailsState, ExtensionItem, ExtensionPreferenceGroup,
    ExtensionsPageProps, ExtensionsPreferenceProps, MainWindow, PreferenceItem,
    pages::PageHandler,
    utils::{extension_item_from_detail, extension_item_from_manifest},
};

pub static PREFERENCES: &[&LazyLock<ProtoPreferenceItem>] = &[&EXTENSION_REGISTRIES];

pub static TASTE_EXPLORER_PREFERENCES: &[&LazyLock<ProtoPreferenceItem>] = &[
    &RECOMMENDATION_ENGINE_MODE,
    &RECOMMENDATION_EXPLORATION_RATIO,
    &RECOMMENDATION_VIBE,
    &RECOMMENDATION_LANGUAGE_MODE,
    &RECOMMENDATION_PREFERRED_LANGUAGES,
    &RECOMMENDATION_PREFERRED_GENRES,
    &RECOMMENDATION_ONLINE_DISCOVERY,
];

#[derive(Clone)]
pub(crate) struct PendingExtensionPrompt {
    pub(crate) manifest: Box<ExtensionManifest>,
    pub(crate) local_package_path: String,
    pub(crate) is_unsigned: bool,
    pub(crate) unsigned_manifest_path: Option<PathBuf>,
}

pub(crate) type PromptQueue = Arc<Mutex<VecDeque<PendingExtensionPrompt>>>;

pub struct ExtensionsPageHandler {
    main_window: MainWindow,
    state_manager: StateManager,
    prompt_queue: PromptQueue,
    cancel_handles: Arc<Mutex<Vec<CancelHandle>>>,
    is_visible: Arc<AtomicBool>,
}

impl ExtensionsPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(main_window: &MainWindow, state_manager: &StateManager) -> Self {
        Self {
            main_window: main_window.clone_strong(),
            state_manager: state_manager.clone(),
            prompt_queue: Arc::new(Mutex::new(VecDeque::new())),
            cancel_handles: Arc::new(Mutex::new(Vec::new())),
            is_visible: Arc::new(AtomicBool::new(false)),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_preferences() -> Vec<ProtoPreferenceItem> { clone_lazy_preferences(PREFERENCES) }

    #[cfg(test)]
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn cancel_handles_len(&self) -> usize { self.cancel_handles.lock().unwrap().len() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn apply_extension_loading(
        main_window: &MainWindow,
        package_name: &str,
        approved_item: Option<ExtensionItem>,
        loading: bool,
        download_progress: Option<f32>,
    ) {
        let model = main_window.global::<ExtensionsPageProps>().get_extensions();
        for idx in 0..model.row_count() {
            if let Some(mut item) = model.row_data(idx) {
                if item.package_name == package_name {
                    item.loading = loading;
                    if loading {
                        item.is_installed = true;
                    }
                    item.download_progress = download_progress.unwrap_or(-1.0);
                    model.set_row_data(idx, item);
                    main_window.window().request_redraw();
                    return;
                }
            }
        }

        if loading {
            if let Some(mut item) = approved_item {
                item.loading = true;
                item.is_installed = true;
                item.download_progress = download_progress.unwrap_or(-1.0);
                let mut items = Vec::with_capacity(model.row_count() + 1);
                items.push(item);
                for idx in 0..model.row_count() {
                    if let Some(existing) = model.row_data(idx) {
                        items.push(existing);
                    }
                }
                main_window
                    .global::<ExtensionsPageProps>()
                    .set_extensions(ModelRc::new(VecModel::from(items)));
                main_window.window().request_redraw();
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn render_extensions(
        main_window: &MainWindow,
        state_manager: &StateManager,
        extensions: Vec<ExtensionInfo>,
        install_progress: HashMap<String, ExtensionInstallProgress>,
    ) {
        let cache_dir = state_manager.get_cache_dir();
        let mut items: Vec<ExtensionItem> = extensions
            .into_iter()
            .map(|ext| {
                let mut item = match ext {
                    ExtensionInfo::Local(detail) => extension_item_from_detail(detail, &cache_dir),
                    ExtensionInfo::Remote(manifest) => {
                        extension_item_from_manifest(manifest, &cache_dir)
                    }
                    ExtensionInfo::LocalPath(_) => unreachable!(),
                };
                if let Some(progress) = install_progress.get(item.package_name.as_str()) {
                    item.loading = true;
                    item.is_installed = true;
                    item.download_progress = match progress.stage {
                        ExtensionInstallStage::Downloading => progress.progress.unwrap_or(-1.0),
                        ExtensionInstallStage::Installing => -1.0,
                    };
                }
                item
            })
            .collect();

        items.sort_by(|a, b| {
            let rank = |item: &ExtensionItem| {
                if item.is_installed && !item.has_started {
                    0
                } else if item.is_installed {
                    1
                } else {
                    2 // Remote / uninstalled
                }
            };
            rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name))
        });

        main_window
            .global::<ExtensionsPageProps>()
            .set_extensions(ModelRc::new(VecModel::from(items)));
        main_window.window().request_redraw();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn setup_callbacks(&self) {
        let state_manager = self.state_manager.clone();
        let main_window_weak = self.main_window.as_weak();
        let prompt_queue = self.prompt_queue.clone();

        crate::slint_cb!(
            self.main_window.global::<AppCallbacks>(),
            on_refresh_extension_registries,
            clone[main_window_weak, state_manager],
            move || {
                if state_manager
                    .get_extension_handler()
                    .is_fetching_remote_manifests()
                {
                    return;
                }
                if let Some(main_window) = main_window_weak.upgrade() {
                    let props = main_window.global::<ExtensionsPageProps>();
                    if props.get_is_refreshing_registries() {
                        return;
                    }
                    props.set_is_refreshing_registries(true);
                }
                let main_window_weak = main_window_weak.clone();
                let state_manager = state_manager.clone();
                tokio::spawn(
                    async move {
                        Self::refresh_extension_registries(&state_manager).await;
                        let is_fetching = state_manager
                            .get_extension_handler()
                            .is_fetching_remote_manifests();
                        Self::set_refreshing_registries(main_window_weak, is_fetching);
                    }
                    .in_current_span(),
                );
            }
        );

        crate::slint_cb!(
            self.main_window.global::<AppCallbacks>(),
            on_toggle_extension,
            clone [main_window_weak, state_manager, prompt_queue],
            move |package_name| {
                let package_name = package_name.to_string();
                let main_window_weak = main_window_weak.clone();
                let state_manager = state_manager.clone();
                let prompt_queue = prompt_queue.clone();
                tokio::spawn(
                    async move {
                        Self::handle_toggle_extension(
                            package_name,
                            state_manager,
                            main_window_weak,
                            prompt_queue,
                        )
                        .await;
                    }
                    .in_current_span(),
                );
            }
        );

        crate::slint_cb!(
            self.main_window.global::<AppCallbacks>(),
            on_install_extension,
            clone [main_window_weak, state_manager, prompt_queue],
            move |file_path| {
                let file_path = file_path.to_string();
                let main_window_weak = main_window_weak.clone();
                let state_manager = state_manager.clone();
                let prompt_queue = prompt_queue.clone();
                tokio::spawn(
                    async move {
                        Self::install_local_extension(
                            file_path,
                            state_manager,
                            main_window_weak,
                            prompt_queue,
                        )
                        .await;
                    }
                    .in_current_span(),
                );
            }
        );

        crate::slint_cb!(
            self.main_window.global::<ExtensionDetailsState>(),
            on_approve,
            clone [main_window_weak, state_manager, prompt_queue],
            move || {
                if let Some(main_window) = main_window_weak.upgrade() {
                    let details_state = main_window.global::<ExtensionDetailsState>();
                    let approved_item = details_state.get_item();
                    let package_name = approved_item.package_name.to_string();
                    let local_path = details_state.get_local_package_path().to_string();
                    let is_unsigned_start = details_state.get_is_unsigned_start_prompt();
                    Self::clear_modal_state(&details_state);
                    Self::show_next_queued_prompt(&main_window, &state_manager, &prompt_queue);

                    if !is_unsigned_start {
                        Self::apply_extension_loading(
                            &main_window,
                            &package_name,
                            Some(approved_item),
                            true,
                            None,
                        );
                    }

                    let state_manager = state_manager.clone();
                    let main_window_weak = main_window_weak.clone();
                    tokio::spawn(
                        async move {
                            let handler = state_manager.get_extension_handler();
                            if is_unsigned_start {
                                let manifest_path = PathBuf::from(local_path);
                                if let Err(e) = handler.load_extension(&manifest_path, true).await {
                                    tracing::error!("load_extension: Failed: {:?}", e);
                                }
                                return;
                            }
                            let info = if !local_path.is_empty() {
                                Some(ExtensionInfo::LocalPath(PathBuf::from(local_path)))
                            } else {
                                handler
                                    .get_all_extensions()
                                    .await
                                    .into_iter()
                                    .find(|ext| ext.package_name() == package_name)
                            };
                            if let Some(info) = info {
                                if let Err(e) = handler.install_extension(info).await {
                                    tracing::error!("approve_extension_install: Failed: {:?}", e);
                                    Self::refresh_extensions_view(main_window_weak, state_manager)
                                        .await;
                                }
                            } else {
                                Self::refresh_extensions_view(main_window_weak, state_manager)
                                    .await;
                            }
                        }
                        .in_current_span(),
                    );
                }
            }
        );

        crate::slint_cb!(
            self.main_window.global::<ExtensionDetailsState>(),
            on_reject,
            clone [main_window_weak, state_manager, prompt_queue],
            move || {
                if let Some(main_window) = main_window_weak.upgrade() {
                    let details_state = main_window.global::<ExtensionDetailsState>();
                    let package_name = details_state.get_item().package_name.to_string();
                    let is_unsigned_start = details_state.get_is_unsigned_start_prompt();
                    Self::clear_modal_state(&details_state);
                    Self::show_next_queued_prompt(&main_window, &state_manager, &prompt_queue);
                    if is_unsigned_start {
                        state_manager
                            .get_extension_handler()
                            .reject_unsigned_extension(&package_name);
                    }
                }
            }
        );

        crate::slint_cb!(
            self.main_window.global::<AppCallbacks>(),
            on_update_all_extensions,
            clone [main_window_weak, state_manager],
            move || {
                let main_window_weak = main_window_weak.clone();
                if let Some(main_window) = main_window_weak.upgrade() {
                    main_window
                        .global::<ExtensionsPageProps>()
                        .set_has_updates(false);
                }
                let state_manager = state_manager.clone();
                tokio::spawn(
                    async move {
                        tracing::info!("on_update_all_extensions");
                        let handler = state_manager.get_extension_handler();
                        if let Err(e) = handler.update_all_extensions().await {
                            tracing::error!("on_update_all_extensions: Failed: {:?}", e);
                            handler.check_for_updates();
                            let has_updates = handler.has_updates();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(main_window) = main_window_weak.upgrade() {
                                    main_window
                                        .global::<ExtensionsPageProps>()
                                        .set_has_updates(has_updates);
                                }
                            });
                        }
                    }
                    .in_current_span(),
                );
            }
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn set_refreshing_registries(
        main_window_weak: slint::Weak<MainWindow>,
        is_refreshing: bool,
    ) {
        if let Err(e) = invoke_from_event_loop(move || {
            if let Some(main_window) = main_window_weak.upgrade() {
                main_window
                    .global::<ExtensionsPageProps>()
                    .set_is_refreshing_registries(is_refreshing);
            }
        }) {
            tracing::error!(
                "set_refreshing_registries: Failed to invoke from event loop: {:?}",
                e
            );
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn refresh_extension_registries(state_manager: &StateManager) {
        let preferences = state_manager.get_preference_config();
        let registries = preferences
            .load(&EXTENSION_REGISTRIES)
            .value::<Vec<String>>()
            .unwrap_or_default();
        let handler = state_manager.get_extension_handler();
        if let Err(e) = handler
            .fetch_remote_manifests(registries.into_iter().collect())
            .await
        {
            tracing::error!(
                "refresh_extension_registries: Failed to fetch remote manifests: {:?}",
                e
            );
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn handle_toggle_extension(
        package_name: String,
        state_manager: StateManager,
        main_window_weak: slint::Weak<MainWindow>,
        prompt_queue: PromptQueue,
    ) {
        tracing::info!("handle_toggle_extension: {}", package_name);
        let handler = state_manager.get_extension_handler();
        let extensions = handler.get_all_extensions().await;
        let ext_info = extensions.into_iter().find(|ext| match ext {
            ExtensionInfo::Local(detail) => detail.package_name == package_name,
            ExtensionInfo::Remote(manifest) => manifest.package_name == package_name,
            _ => false,
        });

        let Some(info) = ext_info else {
            return;
        };

        match info {
            ExtensionInfo::Local(detail) => {
                if let Err(e) = handler.remove_extension(detail.package_name).await {
                    tracing::error!(
                        "handle_toggle_extension: Failed to remove extension: {:?}",
                        e
                    );
                }
            }
            ExtensionInfo::Remote(manifest) => {
                Self::enqueue_or_show_prompt(
                    main_window_weak,
                    state_manager,
                    prompt_queue,
                    PendingExtensionPrompt {
                        manifest: Box::new(manifest),
                        local_package_path: String::new(),
                        is_unsigned: false,
                        unsigned_manifest_path: None,
                    },
                );
            }
            _ => {}
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn clear_modal_state(details_state: &ExtensionDetailsState) {
        details_state.set_show_modal(false);
        details_state.set_show_install_prompt(false);
        details_state.set_is_unsigned_start_prompt(false);
        details_state.set_local_package_path("".into());
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn apply_prompt(
        main_window: &MainWindow,
        state_manager: &StateManager,
        prompt: PendingExtensionPrompt,
    ) {
        let details_state = main_window.global::<ExtensionDetailsState>();
        Self::clear_modal_state(&details_state);
        let cache_dir = state_manager.get_cache_dir();
        let mut item = extension_item_from_manifest(*prompt.manifest, &cache_dir);
        item.is_unsigned = prompt.is_unsigned;
        details_state.set_item(item);
        let is_unsigned_start_prompt = prompt.unsigned_manifest_path.is_some();
        let stored_path = prompt
            .unsigned_manifest_path
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or(prompt.local_package_path);
        details_state.set_local_package_path(stored_path.into());
        details_state.set_is_unsigned_start_prompt(is_unsigned_start_prompt);
        details_state.set_show_install_prompt(true);
        details_state.set_show_modal(true);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn show_next_queued_prompt(
        main_window: &MainWindow,
        state_manager: &StateManager,
        prompt_queue: &PromptQueue,
    ) {
        let next = prompt_queue.lock().unwrap().pop_front();
        if let Some(prompt) = next {
            Self::apply_prompt(main_window, state_manager, prompt);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn queue_or_apply_prompt(
        main_window: &MainWindow,
        state_manager: &StateManager,
        prompt_queue: &PromptQueue,
        prompt: PendingExtensionPrompt,
    ) {
        let details_state = main_window.global::<ExtensionDetailsState>();
        if !details_state.get_show_modal() {
            Self::apply_prompt(main_window, state_manager, prompt);
            return;
        }
        if details_state.get_show_install_prompt()
            && details_state.get_item().package_name.as_str()
                == prompt.manifest.package_name.as_str()
        {
            return;
        }
        let mut queue = prompt_queue.lock().unwrap();
        if queue
            .iter()
            .any(|queued| queued.manifest.package_name == prompt.manifest.package_name)
        {
            return;
        }
        queue.push_back(prompt);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn enqueue_or_show_prompt(
        main_window_weak: slint::Weak<MainWindow>,
        state_manager: StateManager,
        prompt_queue: PromptQueue,
        prompt: PendingExtensionPrompt,
    ) {
        let _ = invoke_from_event_loop(move || {
            let Some(main_window) = main_window_weak.upgrade() else {
                return;
            };
            Self::queue_or_apply_prompt(&main_window, &state_manager, &prompt_queue, prompt);
        });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn install_local_extension(
        file_path: String,
        state_manager: StateManager,
        main_window_weak: slint::Weak<MainWindow>,
        prompt_queue: PromptQueue,
    ) {
        tracing::info!("install_local_extension: {}", file_path);
        let handler = state_manager.get_extension_handler();
        let ext_path = PathBuf::from(&file_path);
        match handler.inspect_extension_package(&ext_path) {
            Ok(inspected) => {
                Self::enqueue_or_show_prompt(
                    main_window_weak,
                    state_manager,
                    prompt_queue,
                    PendingExtensionPrompt {
                        manifest: Box::new(inspected.manifest),
                        local_package_path: file_path,
                        is_unsigned: inspected.signature_status == SignatureStatus::Unsigned,
                        unsigned_manifest_path: None,
                    },
                );
            }
            Err(e) => {
                tracing::error!(
                    "install_local_extension: Failed to inspect package: {:?}",
                    e
                );
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn refresh_extensions_view(
        main_window_weak: slint::Weak<MainWindow>,
        state_manager: StateManager,
    ) {
        let handler = state_manager.get_extension_handler();
        let extensions = handler.get_all_extensions().await;
        let install_progress = handler.get_install_progress();
        let has_updates = handler.has_updates();
        let state_manager_render = state_manager.clone();
        let window_weak = main_window_weak.clone();
        if let Err(e) = invoke_from_event_loop(move || {
            if let Some(main_window) = window_weak.upgrade() {
                main_window
                    .global::<ExtensionsPageProps>()
                    .set_has_updates(has_updates);
                Self::render_extensions(
                    &main_window,
                    &state_manager_render,
                    extensions,
                    install_progress,
                );
            }
        }) {
            tracing::error!("Failed to invoke from event loop: {:?}", e);
        }
        Self::refresh_preferences(main_window_weak, state_manager).await;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn refresh_preferences(
        main_window_weak: slint::Weak<MainWindow>,
        state_manager: StateManager,
    ) {
        let config = state_manager.get_preference_config();
        let handler = state_manager.get_extension_handler();
        let installed = handler.get_installed_extensions();

        let loaded_static: Vec<ProtoPreferenceItem> =
            PREFERENCES.iter().map(|pref| config.load(pref)).collect();

        let mut loaded_ext_groups = Vec::new();
        for ext in installed {
            let display_name = if !ext.name.is_empty() {
                ext.name.clone()
            } else {
                ext.package_name.clone()
            };

            let group_items: Vec<ProtoPreferenceItem> = if !ext.preferences.is_empty() {
                ext.preferences
                    .into_iter()
                    .map(|mut p| {
                        p.id = format!("ext:{}:{}", ext.package_name, p.id);
                        config.load(&p)
                    })
                    .collect()
            } else if ext.package_name == TASTE_EXPLORER_PACKAGE {
                TASTE_EXPLORER_PREFERENCES
                    .iter()
                    .map(|pref| config.load(pref))
                    .collect()
            } else {
                continue;
            };
            loaded_ext_groups.push((ext.package_name, display_name, group_items));
        }

        let _ = slint::invoke_from_event_loop(move || {
            if let Some(main_window) = main_window_weak.upgrade() {
                let mut extension_groups = Vec::new();
                for (package_name, display_name, group_items) in loaded_ext_groups {
                    let slint_group_items: Vec<PreferenceItem> =
                        group_items.into_iter().map(PreferenceItem::from).collect();
                    extension_groups.push(ExtensionPreferenceGroup {
                        package_name: package_name.into(),
                        display_name: display_name.into(),
                        preferences: ModelRc::new(VecModel::from(slint_group_items)),
                    });
                }

                let slint_static: Vec<PreferenceItem> = loaded_static
                    .into_iter()
                    .map(PreferenceItem::from)
                    .collect();
                let prefs_global = main_window.global::<ExtensionsPreferenceProps>();
                prefs_global.set_static_preferences(ModelRc::new(VecModel::from(slint_static)));
                prefs_global
                    .set_extension_preferences(ModelRc::new(VecModel::from(extension_groups)));
            }
        });
    }
}

impl PageHandler for ExtensionsPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn initialize(&self) {
        tracing::info!("ExtensionsPageHandler: Initializing");
        self.setup_callbacks();

        let state_manager = self.state_manager.clone();
        let main_window_weak = self.main_window.as_weak();
        let prompt_queue = self.prompt_queue.clone();
        let handler = state_manager.get_extension_handler();

        let cancel_unsigned = handler.on_unsigned_extension.listen({
            let main_window_weak = main_window_weak.clone();
            let state_manager = state_manager.clone();
            let prompt_queue = prompt_queue.clone();
            move |unsigned| {
                Self::enqueue_or_show_prompt(
                    main_window_weak.clone(),
                    state_manager.clone(),
                    prompt_queue.clone(),
                    PendingExtensionPrompt {
                        manifest: Box::new(unsigned.manifest.clone()),
                        local_package_path: String::new(),
                        is_unsigned: true,
                        unsigned_manifest_path: Some(unsigned.manifest_path.clone()),
                    },
                );
            }
        });

        let cancel_ext = handler.on_extensions_updated.listen({
            let main_window_weak = main_window_weak.clone();
            let state_manager = state_manager.clone();
            let is_visible = self.is_visible.clone();
            move |_| {
                if !is_visible.load(Ordering::Relaxed) {
                    return;
                }
                let main_window_weak = main_window_weak.clone();
                let state_manager = state_manager.clone();
                tokio::spawn(
                    Self::refresh_extensions_view(main_window_weak, state_manager)
                        .in_current_span(),
                );
            }
        });

        let cancel_remote = handler.on_remote_manifests_updated.listen({
            let main_window_weak = main_window_weak.clone();
            let state_manager = state_manager.clone();
            let is_visible = self.is_visible.clone();
            move |_| {
                if !is_visible.load(Ordering::Relaxed) {
                    return;
                }
                let main_window_weak = main_window_weak.clone();
                let state_manager = state_manager.clone();
                tokio::spawn(
                    Self::refresh_extensions_view(main_window_weak, state_manager)
                        .in_current_span(),
                );
            }
        });

        let cancel_fetching = handler.on_remote_manifests_fetching.listen({
            let main_window_weak = main_window_weak.clone();
            move |is_fetching| {
                Self::set_refreshing_registries(main_window_weak.clone(), is_fetching);
            }
        });

        let cancel_pref = handler.on_preferences_updated.listen({
            let main_window_weak = main_window_weak.clone();
            let state_manager = state_manager.clone();
            move |_| {
                let main_window_weak = main_window_weak.clone();
                let state_manager = state_manager.clone();
                tokio::spawn(
                    async move {
                        Self::refresh_preferences(main_window_weak, state_manager).await;
                    }
                    .in_current_span(),
                );
            }
        });

        let cancel_progress = handler.on_extension_install_progress.listen({
            let main_window_weak = main_window_weak.clone();
            let is_visible = self.is_visible.clone();
            move |progress| {
                if !is_visible.load(Ordering::Relaxed) {
                    return;
                }
                let main_window_weak = main_window_weak.clone();
                let download_progress = match progress.stage {
                    ExtensionInstallStage::Downloading => progress.progress,
                    ExtensionInstallStage::Installing => None,
                };
                let package_name = progress.package_name.clone();
                let _ = invoke_from_event_loop(move || {
                    if let Some(main_window) = main_window_weak.upgrade() {
                        Self::apply_extension_loading(
                            &main_window,
                            &package_name,
                            None,
                            true,
                            download_progress,
                        );
                    }
                });
            }
        });

        {
            let mut handles = self.cancel_handles.lock().unwrap();
            handles.push(cancel_unsigned);
            handles.push(cancel_ext);
            handles.push(cancel_remote);
            handles.push(cancel_fetching);
            handles.push(cancel_pref);
            handles.push(cancel_progress);
        }

        for unsigned in handler.get_pending_unsigned_extensions() {
            Self::enqueue_or_show_prompt(
                main_window_weak.clone(),
                state_manager.clone(),
                prompt_queue.clone(),
                PendingExtensionPrompt {
                    manifest: Box::new(unsigned.manifest),
                    local_package_path: String::new(),
                    is_unsigned: true,
                    unsigned_manifest_path: Some(unsigned.manifest_path),
                },
            );
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_show(&self) {
        tracing::info!("ExtensionsPageHandler: on_show");
        self.is_visible.store(true, Ordering::Relaxed);
        let state_manager = self.state_manager.clone();
        let main_window_weak = self.main_window.as_weak();
        self.main_window
            .global::<ExtensionsPageProps>()
            .set_is_refreshing_registries(
                state_manager
                    .get_extension_handler()
                    .is_fetching_remote_manifests(),
            );

        tokio::spawn(
            Self::refresh_extensions_view(main_window_weak, state_manager).in_current_span(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_hide(&self) {
        tracing::info!("ExtensionsPageHandler: on_hide");
        self.is_visible.store(false, Ordering::Relaxed);
        self.main_window
            .global::<ExtensionsPageProps>()
            .set_extensions(ModelRc::default());
    }
}
