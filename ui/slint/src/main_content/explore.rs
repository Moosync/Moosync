use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use preferences::keys::{
    RECOMMENDATION_ENGINE_MODE, RECOMMENDATION_EXPLORATION_RATIO, RECOMMENDATION_LANGUAGE_MODE,
    RECOMMENDATION_ONLINE_DISCOVERY, RECOMMENDATION_PREFERRED_GENRES,
    RECOMMENDATION_PREFERRED_LANGUAGES, RECOMMENDATION_VIBE,
};
use slint::{ComponentHandle, Weak};
use state_manager::StateManager;
use tracing::debug;

use crate::{
    AppProps, ExplorePageProps, MainWindow, Pages,
    main_content::explore_feed::{play_active_feed, start_fetch, sync_active_feed},
    pages::PageHandler,
};

/// Manages Explore page callbacks, lifecycle, and recommendation feed
/// coordination.
pub struct ExplorePageHandler {
    main_window: MainWindow,
    state_manager: StateManager,
    fetch_generation: Arc<AtomicU64>,
    has_loaded: Arc<AtomicBool>,
}

impl ExplorePageHandler {
    /// Creates a new `ExplorePageHandler` bound to the given window and state
    /// manager.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(main_window: &MainWindow, state_manager: &StateManager) -> Self {
        Self {
            main_window: main_window.clone_strong(),
            state_manager: state_manager.clone(),
            fetch_generation: Arc::new(AtomicU64::new(0)),
            has_loaded: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Invalidates cached Explore state and refreshes immediately when Explore
    /// is active.
    #[tracing::instrument(level = "debug", skip_all)]
    fn invalidate_cache(
        main_window_weak: Weak<MainWindow>,
        state_manager: StateManager,
        fetch_generation: Arc<AtomicU64>,
        has_loaded: Arc<AtomicBool>,
    ) {
        has_loaded.store(false, Ordering::SeqCst);
        fetch_generation.fetch_add(1, Ordering::SeqCst);
        let weak_for_fetch = main_window_weak.clone();
        let _ = main_window_weak.upgrade_in_event_loop(move |main_window| {
            if main_window.global::<AppProps>().get_active_page() == Pages::Explore {
                has_loaded.store(true, Ordering::SeqCst);
                start_fetch(weak_for_fetch, state_manager, fetch_generation, false);
            }
        });
    }
}

impl PageHandler for ExplorePageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn initialize(&self) {
        let weak_select = self.main_window.as_weak();
        crate::slint_cb!(
            self.main_window.global::<ExplorePageProps>(),
            on_select_provider,
            move |key| {
                if let Some(main_window) = weak_select.upgrade() {
                    main_window
                        .global::<ExplorePageProps>()
                        .set_selected_provider_key(key);
                    sync_active_feed(&main_window, false);
                }
            }
        );

        let weak_refresh = self.main_window.as_weak();
        let state_manager_refresh = self.state_manager.clone();
        let generation_refresh = Arc::clone(&self.fetch_generation);
        let loaded_refresh = Arc::clone(&self.has_loaded);
        crate::slint_cb!(
            self.main_window.global::<ExplorePageProps>(),
            on_refresh,
            move || {
                loaded_refresh.store(true, Ordering::SeqCst);
                start_fetch(
                    weak_refresh.clone(),
                    state_manager_refresh.clone(),
                    Arc::clone(&generation_refresh),
                    true,
                );
            }
        );

        let weak_play = self.main_window.as_weak();
        let state_manager_play = self.state_manager.clone();
        crate::slint_cb!(
            self.main_window.global::<ExplorePageProps>(),
            on_play_all,
            move || {
                if let Some(main_window) = weak_play.upgrade() {
                    play_active_feed(&main_window, &state_manager_play, false);
                }
            }
        );

        let weak_shuffle = self.main_window.as_weak();
        let state_manager_shuffle = self.state_manager.clone();
        crate::slint_cb!(
            self.main_window.global::<ExplorePageProps>(),
            on_shuffle_all,
            move || {
                if let Some(main_window) = weak_shuffle.upgrade() {
                    play_active_feed(&main_window, &state_manager_shuffle, true);
                }
            }
        );

        let extension_handler = self.state_manager.get_extension_handler();
        let weak_extension = self.main_window.as_weak();
        let state_manager_extension = self.state_manager.clone();
        let generation_extension = Arc::clone(&self.fetch_generation);
        let loaded_extension = Arc::clone(&self.has_loaded);
        let _ = extension_handler.on_extensions_updated.listen(move |()| {
            Self::invalidate_cache(
                weak_extension.clone(),
                state_manager_extension.clone(),
                Arc::clone(&generation_extension),
                Arc::clone(&loaded_extension),
            );
        });

        let weak_account = self.main_window.as_weak();
        let state_manager_account = self.state_manager.clone();
        let generation_account = Arc::clone(&self.fetch_generation);
        let loaded_account = Arc::clone(&self.has_loaded);
        let _ = extension_handler.on_accounts_updated.listen(move |_| {
            Self::invalidate_cache(
                weak_account.clone(),
                state_manager_account.clone(),
                Arc::clone(&generation_account),
                Arc::clone(&loaded_account),
            );
        });

        let weak_preference = self.main_window.as_weak();
        let state_manager_preference = self.state_manager.clone();
        let generation_preference = Arc::clone(&self.fetch_generation);
        let loaded_preference = Arc::clone(&self.has_loaded);
        self.state_manager
            .get_preference_config()
            .on_preference_changed
            .listen_filtered_immediate(
                move |_| {
                    state_manager_preference
                        .get_recommendation_service()
                        .invalidate_cache();
                    Self::invalidate_cache(
                        weak_preference.clone(),
                        state_manager_preference.clone(),
                        Arc::clone(&generation_preference),
                        Arc::clone(&loaded_preference),
                    );
                },
                vec![
                    RECOMMENDATION_ENGINE_MODE.id.clone(),
                    RECOMMENDATION_EXPLORATION_RATIO.id.clone(),
                    RECOMMENDATION_VIBE.id.clone(),
                    RECOMMENDATION_LANGUAGE_MODE.id.clone(),
                    RECOMMENDATION_PREFERRED_LANGUAGES.id.clone(),
                    RECOMMENDATION_PREFERRED_GENRES.id.clone(),
                    RECOMMENDATION_ONLINE_DISCOVERY.id.clone(),
                ],
            );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_show(&self) {
        debug!("ExplorePage: on_show triggered");
        if self.has_loaded.load(Ordering::SeqCst) {
            sync_active_feed(&self.main_window, true);
            return;
        }
        self.has_loaded.store(true, Ordering::SeqCst);
        start_fetch(
            self.main_window.as_weak(),
            self.state_manager.clone(),
            Arc::clone(&self.fetch_generation),
            false,
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_hide(&self) {
        debug!("ExplorePage: on_hide preserving recommendations");
    }
}
