use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

use extensions::{Extension, ExtensionGroupExt};
use extensions_proto::moosync::types::{
    ExtensionDetail, ExtensionProviderScope, RequestedRecommendationsRequest,
};
use futures::StreamExt;
use preferences::keys::{
    RECOMMENDATION_ENGINE_MODE, RECOMMENDATION_EXPLORATION_RATIO, RECOMMENDATION_LANGUAGE_MODE,
    RECOMMENDATION_ONLINE_DISCOVERY, RECOMMENDATION_PREFERRED_GENRES,
    RECOMMENDATION_PREFERRED_LANGUAGES, RECOMMENDATION_VIBE,
};
use slint::{ComponentHandle, ModelRc, VecModel};
use songs_proto::moosync::types::Song;
use state_manager::StateManager;
use tracing::Instrument;

use crate::{
    AppProps, ExplorePageProps, MainWindow, Pages, ProviderRecommendations, SongModel,
    error::UiError,
    pages::PageHandler,
    utils::{IntoVec, make_lazy_song_model},
};

type RecommendationItem = (ExtensionDetail, Vec<Song>);

const EXPLORE_CACHE_TTL: Duration = Duration::from_secs(300);

static EXPLORE_CACHE: LazyLock<Mutex<HashMap<PathBuf, (Instant, Vec<RecommendationItem>)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub struct ExplorePageHandler {
    main_window: MainWindow,
    state_manager: StateManager,
}

impl ExplorePageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(main_window: &MainWindow, state_manager: &StateManager) -> Self {
        Self {
            main_window: main_window.clone_strong(),
            state_manager: state_manager.clone(),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn invalidate_cache_for(cache_dir: &Path) {
        EXPLORE_CACHE.lock().unwrap().remove(cache_dir);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn read_cached_recommendations(cache_dir: &Path) -> Option<Vec<RecommendationItem>> {
        let guard = EXPLORE_CACHE.lock().unwrap();
        let (stored_at, items) = guard.get(cache_dir)?;
        (stored_at.elapsed() < EXPLORE_CACHE_TTL).then(|| items.clone())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn write_cached_recommendations(cache_dir: PathBuf, items: Vec<RecommendationItem>) {
        EXPLORE_CACHE
            .lock()
            .unwrap()
            .insert(cache_dir, (Instant::now(), items));
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_extension_recommendations(ext: &Extension) -> Result<Vec<Song>, UiError> {
        let resp = ext
            .get_recommendations(RequestedRecommendationsRequest {
                refresh: false,
                related_songs: vec![],
            })
            .await?;
        Ok(resp.songs)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn build_provider_recommendation(
        main_window: &MainWindow,
        state_manager: &StateManager,
        item: RecommendationItem,
    ) -> ProviderRecommendations {
        let (detail, songs) = item;
        let pkg = &detail.package_name;
        let song_models = songs
            .into_iter()
            .map(|mut s| {
                if !pkg.is_empty() {
                    if let Some(inner) = s.song.as_mut() {
                        if inner.extension.is_none() {
                            inner.extension = Some(pkg.clone());
                        }
                    }
                }
                SongModel::from(s)
            })
            .collect::<Vec<SongModel>>();
        let mapped_songs = make_lazy_song_model(main_window, state_manager, song_models);
        ProviderRecommendations {
            provider_name: detail.name.into(),
            provider_extension: detail.package_name.into(),
            songs: mapped_songs,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn append_recommendation(
        main_window: &MainWindow,
        state_manager: &StateManager,
        item: RecommendationItem,
    ) {
        let props = main_window.global::<ExplorePageProps>();
        let mut list = props.get_provider_recommendations().into_vec();
        list.push(Self::build_provider_recommendation(
            main_window,
            state_manager,
            item,
        ));
        props.set_provider_recommendations(ModelRc::new(VecModel::from(list)));
    }
}

impl PageHandler for ExplorePageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn initialize(&self) {
        let ext_handler = self.state_manager.get_extension_handler();
        let cache_dir_ext = self.state_manager.get_cache_dir();
        ext_handler.on_extensions_updated.listen(move |()| {
            Self::invalidate_cache_for(&cache_dir_ext);
        });
        let cache_dir_acct = self.state_manager.get_cache_dir();
        ext_handler.on_accounts_updated.listen(move |_| {
            Self::invalidate_cache_for(&cache_dir_acct);
        });
        let cache_dir_pref = self.state_manager.get_cache_dir();
        self.state_manager
            .get_preference_config()
            .on_preference_changed
            .listen_filtered_immediate(
                move |_| {
                    Self::invalidate_cache_for(&cache_dir_pref);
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
        tracing::debug!("ExplorePage: on_show triggered");
        let cache_dir = self.state_manager.get_cache_dir();
        if let Some(cached) = Self::read_cached_recommendations(&cache_dir) {
            let props = self.main_window.global::<ExplorePageProps>();
            let list: Vec<ProviderRecommendations> = cached
                .into_iter()
                .map(|item| {
                    Self::build_provider_recommendation(
                        &self.main_window,
                        &self.state_manager,
                        item,
                    )
                })
                .collect();
            props.set_provider_recommendations(ModelRc::new(VecModel::from(list)));
            props.set_is_loading(false);
            return;
        }

        let props = self.main_window.global::<ExplorePageProps>();
        props.set_provider_recommendations(ModelRc::default());
        props.set_is_loading(true);

        tokio::spawn({
            let state_manager = self.state_manager.clone();
            let main_window_weak = self.main_window.as_weak();
            async move {
                let mut collected_items = Vec::new();
                let builtin_songs = state_manager
                    .get_recommendation_service()
                    .get_explore_recommendations(
                        &state_manager.get_database(),
                        &state_manager.get_preference_config(),
                    )
                    .await;
                if !builtin_songs.is_empty() {
                    let detail = ExtensionDetail {
                        name: "Taste Explorer (ML)".to_string(),
                        package_name: String::new(),
                        ..Default::default()
                    };
                    let item = (detail, builtin_songs);
                    collected_items.push(item.clone());
                    let state_manager_ui = state_manager.clone();
                    let _ = main_window_weak.upgrade_in_event_loop(move |main_window| {
                        if main_window.global::<AppProps>().get_active_page() != Pages::Explore {
                            return;
                        }
                        Self::append_recommendation(&main_window, &state_manager_ui, item);
                    });
                }

                let ext_handler = state_manager.get_extension_handler();
                let rec_extensions = ext_handler
                    .get_extensions_with_scope(ExtensionProviderScope::Recommendations)
                    .await;

                let mut stream = rec_extensions.with(|ext| {
                    async move {
                        (
                            ext.clone(),
                            Self::fetch_extension_recommendations(&ext).await,
                        )
                    }
                    .in_current_span()
                });

                while let Some((ext, res)) = stream.next().await {
                    let detail = ext.get_extension_detail();
                    match res {
                        Ok(songs) => {
                            if !songs.is_empty() {
                                let item = (detail, songs);
                                collected_items.push(item.clone());
                                let state_manager_ui = state_manager.clone();
                                let _ =
                                    main_window_weak.upgrade_in_event_loop(move |main_window| {
                                        if main_window.global::<AppProps>().get_active_page()
                                            != Pages::Explore
                                        {
                                            return;
                                        }
                                        Self::append_recommendation(
                                            &main_window,
                                            &state_manager_ui,
                                            item,
                                        );
                                    });
                            }
                        }
                        Err(e) => {
                            tracing::error!(
                                "Failed to fetch recommendations from extension '{}': {:?}",
                                detail.package_name,
                                e
                            );
                        }
                    }
                }

                Self::write_cached_recommendations(cache_dir, collected_items);
                let _ = main_window_weak.upgrade_in_event_loop(move |main_window| {
                    main_window
                        .global::<ExplorePageProps>()
                        .set_is_loading(false);
                });
            }
            .in_current_span()
        });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_hide(&self) {
        tracing::debug!("ExplorePage: on_hide clearing recommendations");
        let props = self.main_window.global::<ExplorePageProps>();
        props.set_provider_recommendations(ModelRc::default());
        props.set_is_loading(false);
    }
}
