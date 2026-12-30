use std::{
    collections::HashSet,
    mem::take,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use extensions::{Extension, ExtensionGroupExt, sanitize::MAX_RECOMMENDATION_EXCLUSIONS};
use extensions_proto::moosync::types::{
    ExtensionDetail, ExtensionProviderScope, RecommendationContext, RequestedRecommendationsRequest,
};
use futures::{StreamExt, stream};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel, Weak};
use songs_proto::moosync::types::{PlaybackSource, Song};
use state_manager::StateManager;
use tokio::{
    pin, select,
    time::{Instant, sleep_until, timeout},
};
use tracing::{Instrument, error, warn};
use types::{
    prelude::SongsExt,
    recommendations::{
        DEFAULT_MAX_PER_ARTIST, RecommendationBlender, shuffle_songs, song_title_artist_key,
    },
};

use crate::{
    ExplorePageProps, MainWindow, ProviderRecommendations, SongModel,
    error::UiError,
    utils::{IntoVec, LazySongVecModel, make_lazy_song_model},
};

/// Built-in provider key for the blended `For You` Explore feed.
pub const PROVIDER_KEY_FOR_YOU: &str = "builtin:for_you";
/// Built-in provider key for the offline `Rediscover` Explore feed.
pub const PROVIDER_KEY_REDISCOVER: &str = "builtin:rediscover";
/// Built-in provider key for the on-device `Taste Explorer` Explore feed.
pub const PROVIDER_KEY_TASTE_EXPLORER: &str = "builtin:taste_explorer";

const EXPLORE_RECOMMENDATION_TIMEOUT: Duration = Duration::from_secs(12);
const FOR_YOU_INITIAL_BLEND_WINDOW: Duration = Duration::from_millis(1500);
const EXPLORE_RECOMMENDATION_LIMIT: u32 = 30;
const REDISCOVER_STALE_SECONDS: i64 = 14 * 86_400;
const SUPPRESSION_RECENT_WINDOW_SECONDS: i64 = 86_400;

/// Extension metadata paired with its fetched Explore recommendation songs.
pub(crate) type RecommendationItem = (ExtensionDetail, Vec<Song>);

struct SuppressionState {
    wire_exclude_ids: Vec<String>,
    wire_exclude_keys: Vec<String>,
    id_set: HashSet<String>,
    key_set: HashSet<String>,
}

/// Buffers early `For You` provider batches and incrementally blends late
/// arrivals.
pub(crate) struct ForYouWaveState {
    blender: RecommendationBlender,
    pending_batches: Vec<Vec<Song>>,
    flushed_initial: bool,
    blend_deadline: Option<Instant>,
}

impl ForYouWaveState {
    /// Creates a wave state seeded with suppressed song IDs and normalized
    /// keys.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(suppressed_ids: HashSet<String>, suppressed_keys: HashSet<String>) -> Self {
        Self {
            blender: RecommendationBlender::new(
                suppressed_ids,
                suppressed_keys,
                DEFAULT_MAX_PER_ARTIST,
            ),
            pending_batches: Vec::new(),
            flushed_initial: false,
            blend_deadline: None,
        }
    }

    /// Blends and clears buffered initial provider batches.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn flush_pending(&mut self) -> Vec<Song> {
        self.blend_deadline = None;
        self.flushed_initial = true;
        if self.pending_batches.is_empty() {
            return Vec::new();
        }
        self.blender.ingest_batches(take(&mut self.pending_batches))
    }

    /// Buffers early provider batches or incrementally blends late arrivals.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn ingest_provider_songs(&mut self, songs: Vec<Song>) -> Vec<Song> {
        if self.flushed_initial {
            return self.blender.ingest_batch(songs);
        }
        self.pending_batches.push(songs);
        if self.blend_deadline.is_none() {
            self.blend_deadline = Some(Instant::now() + FOR_YOU_INITIAL_BLEND_WINDOW);
        }
        Vec::new()
    }
}

/// Returns the current UNIX timestamp in seconds.
#[tracing::instrument(level = "trace", skip_all)]
fn current_unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|dur| dur.as_secs() as i64)
        .unwrap_or(0)
}

/// Returns the contextual subtitle text for the selected Explore feed key.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn subtitle_for_provider(key: &str, provider_name: &str) -> String {
    match key {
        PROVIDER_KEY_FOR_YOU => "Blended picks from your music providers".to_string(),
        PROVIDER_KEY_REDISCOVER => "Favorites you haven't played in a while".to_string(),
        PROVIDER_KEY_TASTE_EXPLORER => "Picked from your listening taste".to_string(),
        _ if !provider_name.is_empty() => format!("Recommended by {provider_name}"),
        _ => String::new(),
    }
}

/// Returns `true` when `song` matches any suppressed ID or normalized
/// `title|artist` key.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn is_song_suppressed(
    song: &Song,
    suppressed_ids: &HashSet<String>,
    suppressed_keys: &HashSet<String>,
) -> bool {
    let id_match = song
        .get_id()
        .is_some_and(|id| suppressed_ids.contains(id.as_ref()));
    if id_match {
        return true;
    }
    song_title_artist_key(song).is_some_and(|key| suppressed_keys.contains(&key))
}

/// Ensures each song from an extension carries `package_name` in
/// `inner.extension`.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn tag_extension_songs(songs: &mut [Song], package_name: Option<&str>) {
    let Some(package) = package_name.filter(|name| !name.is_empty()) else {
        return;
    };
    for song in songs {
        if let Some(inner) = song.song.as_mut().filter(|inner| inner.extension.is_none()) {
            inner.extension = Some(package.to_string());
        }
    }
}

/// Converts songs to `SongModel` entries, filling `inner.extension` when
/// missing.
#[tracing::instrument(level = "trace", skip_all)]
fn to_song_models(mut songs: Vec<Song>, package_name: Option<&str>) -> Vec<SongModel> {
    tag_extension_songs(&mut songs, package_name);
    songs.into_iter().map(SongModel::from).collect()
}

/// Returns active started extension package names for Rediscover filtering.
#[tracing::instrument(level = "debug", skip_all)]
fn active_extension_packages(state_manager: &StateManager) -> HashSet<String> {
    state_manager
        .get_extension_handler()
        .get_installed_extensions()
        .into_iter()
        .filter(|detail| detail.has_started && detail.error.is_none())
        .map(|detail| detail.package_name)
        .collect()
}

/// Filters a song model in place, preserving loaded cover images where
/// supported.
#[tracing::instrument(level = "debug", skip_all)]
fn remove_matching_from_song_model(
    model: &ModelRc<SongModel>,
    song_ids: &HashSet<String>,
    title_artist_keys: &HashSet<String>,
) -> Option<ModelRc<SongModel>> {
    let keep = |item: &SongModel| {
        if !item.id.is_empty() && song_ids.contains(item.id.as_str()) {
            return false;
        }
        let song = Song::from(item.clone());
        !song_title_artist_key(&song).is_some_and(|key| title_artist_keys.contains(&key))
    };

    if let Some(lazy) = model.as_any().downcast_ref::<LazySongVecModel<SongModel>>() {
        let remaining = lazy.filter_cloned(keep);
        if remaining.len() != lazy.row_count() {
            lazy.sync_items(remaining);
        }
        return None;
    }

    let existing = model.into_vec();
    let remaining: Vec<SongModel> = existing.into_iter().filter(keep).collect();
    Some(ModelRc::new(VecModel::from(remaining)))
}

/// Builds a `ProviderRecommendations` tab entry for a provider or built-in
/// feed.
#[tracing::instrument(level = "debug", skip_all)]
fn build_provider_recommendation(
    main_window: &MainWindow,
    state_manager: &StateManager,
    provider_name: String,
    provider_extension: String,
    is_builtin: bool,
    songs: Vec<Song>,
) -> ProviderRecommendations {
    let package_opt = (!is_builtin).then_some(provider_extension.as_str());
    let song_models = to_song_models(songs, package_opt);
    let mapped_songs = make_lazy_song_model(main_window, state_manager, song_models);
    ProviderRecommendations {
        provider_name: provider_name.into(),
        provider_extension: provider_extension.into(),
        is_builtin,
        songs: mapped_songs,
    }
}

/// Synchronizes `active_songs`, `active_subtitle`, and fallback selection for
/// `selected_provider_key`.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn sync_active_feed(main_window: &MainWindow, allow_fallback: bool) {
    let props = main_window.global::<ExplorePageProps>();
    let list = props.get_provider_recommendations().into_vec();
    if list.is_empty() {
        props.set_active_songs(ModelRc::default());
        props.set_active_subtitle(SharedString::default());
        return;
    }

    let selected_key = props.get_selected_provider_key().to_string();
    let matched = list
        .iter()
        .find(|item| item.provider_extension.as_str() == selected_key);
    let chosen = match matched {
        Some(item) => item,
        None if allow_fallback => {
            let first = &list[0];
            props.set_selected_provider_key(first.provider_extension.clone());
            first
        }
        None => {
            props.set_active_songs(ModelRc::default());
            props.set_active_subtitle(subtitle_for_provider(&selected_key, "").into());
            return;
        }
    };

    props.set_active_songs(chosen.songs.clone());
    props.set_active_subtitle(
        subtitle_for_provider(
            chosen.provider_extension.as_str(),
            chosen.provider_name.as_str(),
        )
        .into(),
    );
}

/// Upserts the offline `Rediscover` chip after `For You` (or at index 0).
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn set_rediscover_feed(
    main_window: &MainWindow,
    state_manager: &StateManager,
    songs: Vec<Song>,
) {
    if songs.is_empty() {
        return;
    }
    let props = main_window.global::<ExplorePageProps>();
    let mut list = props.get_provider_recommendations().into_vec();
    let entry = build_provider_recommendation(
        main_window,
        state_manager,
        "Rediscover".to_string(),
        PROVIDER_KEY_REDISCOVER.to_string(),
        true,
        songs,
    );
    if let Some(existing) = list
        .iter_mut()
        .find(|item| item.provider_extension.as_str() == PROVIDER_KEY_REDISCOVER)
    {
        *existing = entry;
    } else {
        let insert_idx = usize::from(
            list.first()
                .is_some_and(|item| item.provider_extension.as_str() == PROVIDER_KEY_FOR_YOU),
        );
        list.insert(insert_idx, entry);
    }
    props.set_provider_recommendations(ModelRc::new(VecModel::from(list)));
    sync_active_feed(main_window, false);
}

/// Appends new blended songs to the `For You` tab in place without rebinding
/// rendered rows.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn append_for_you_songs(
    main_window: &MainWindow,
    state_manager: &StateManager,
    songs: Vec<Song>,
) {
    if songs.is_empty() {
        return;
    }
    let props = main_window.global::<ExplorePageProps>();
    let mut list = props.get_provider_recommendations().into_vec();
    let existing_lazy = list
        .iter()
        .find(|item| item.provider_extension.as_str() == PROVIDER_KEY_FOR_YOU)
        .and_then(|item| {
            item.songs
                .as_any()
                .downcast_ref::<LazySongVecModel<SongModel>>()
        });
    if let Some(lazy) = existing_lazy {
        let new_models = to_song_models(songs, None);
        lazy.append_items(new_models);
        return;
    }

    let entry = build_provider_recommendation(
        main_window,
        state_manager,
        "For You".to_string(),
        PROVIDER_KEY_FOR_YOU.to_string(),
        true,
        songs,
    );
    list.insert(0, entry);
    props.set_provider_recommendations(ModelRc::new(VecModel::from(list)));
    sync_active_feed(main_window, false);
}

/// Adds a single provider's recommendations tab to `ExplorePageProps`, keeping
/// built-in feeds ahead of extension feeds.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn append_recommendation(
    main_window: &MainWindow,
    state_manager: &StateManager,
    item: RecommendationItem,
) {
    let (detail, songs) = item;
    let props = main_window.global::<ExplorePageProps>();
    let mut list = props.get_provider_recommendations().into_vec();
    let is_builtin = detail.package_name == PROVIDER_KEY_TASTE_EXPLORER;
    let entry = build_provider_recommendation(
        main_window,
        state_manager,
        detail.name,
        detail.package_name,
        is_builtin,
        songs,
    );
    let insert_idx = if is_builtin {
        list.iter().take_while(|item| item.is_builtin).count()
    } else {
        list.len()
    };
    list.insert(insert_idx, entry);
    props.set_provider_recommendations(ModelRc::new(VecModel::from(list)));
    sync_active_feed(main_window, false);
}

/// Immediately removes dismissed songs from all visible Explore feeds in place.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn remove_matching_songs(
    main_window: &MainWindow,
    song_ids: &HashSet<String>,
    title_artist_keys: &HashSet<String>,
) {
    let props = main_window.global::<ExplorePageProps>();
    let mut list = props.get_provider_recommendations().into_vec();
    let mut replaced_any = false;
    for tab in &mut list {
        if let Some(updated_model) =
            remove_matching_from_song_model(&tab.songs, song_ids, title_artist_keys)
        {
            tab.songs = updated_model;
            replaced_any = true;
        }
    }
    if replaced_any {
        props.set_provider_recommendations(ModelRc::new(VecModel::from(list)));
    }
    sync_active_feed(main_window, true);
}

/// Plays the currently visible Explore feed tracks, optionally shuffled, with
/// `PlaybackSource::Explore`.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn play_active_feed(
    main_window: &MainWindow,
    state_manager: &StateManager,
    shuffle: bool,
) {
    let songs_model = main_window.global::<ExplorePageProps>().get_active_songs();
    let mut songs: Vec<Song> = songs_model.into_vec().into_iter().map(Song::from).collect();
    if songs.is_empty() {
        return;
    }
    if shuffle {
        shuffle_songs(&mut songs);
    }
    let state_manager_play = state_manager.clone();
    tokio::spawn(
        async move {
            state_manager_play
                .get_player_handler()
                .play_now_with_origin(songs, PlaybackSource::Explore)
                .await;
        }
        .in_current_span(),
    );
}

/// Loads suppressed song IDs and keys for both wire exclusion lists and client
/// filtering.
#[tracing::instrument(level = "debug", skip_all)]
async fn load_suppression_state(state_manager: &StateManager, now_ts: i64) -> SuppressionState {
    let database = state_manager.get_database();
    let recent_since = now_ts.saturating_sub(SUPPRESSION_RECENT_WINDOW_SECONDS);
    let (suppressed_ids, suppressed_keys) = match database.get_suppressed_songs(recent_since).await
    {
        Ok(pair) => pair,
        Err(err) => {
            error!("Failed to load suppressed songs for Explore: {:?}", err);
            (Vec::new(), Vec::new())
        }
    };

    let wire_exclude_ids = suppressed_ids
        .iter()
        .take(MAX_RECOMMENDATION_EXCLUSIONS)
        .cloned()
        .collect();
    let wire_exclude_keys = suppressed_keys
        .iter()
        .take(MAX_RECOMMENDATION_EXCLUSIONS)
        .cloned()
        .collect();
    SuppressionState {
        wire_exclude_ids,
        wire_exclude_keys,
        id_set: suppressed_ids.into_iter().collect(),
        key_set: suppressed_keys.into_iter().collect(),
    }
}

/// Loads offline Rediscover candidates and dispatches them to the UI thread if
/// still current.
#[tracing::instrument(level = "debug", skip_all)]
async fn load_and_dispatch_rediscover(
    main_window_weak: &Weak<MainWindow>,
    state_manager: &StateManager,
    fetch_generation: &Arc<AtomicU64>,
    generation: u64,
    now_ts: i64,
) {
    let active_extensions = active_extension_packages(state_manager);
    let stale_before = now_ts.saturating_sub(REDISCOVER_STALE_SECONDS);
    let rediscover_songs = match state_manager
        .get_database()
        .get_rediscover_songs(
            stale_before,
            EXPLORE_RECOMMENDATION_LIMIT,
            &active_extensions,
        )
        .await
    {
        Ok(songs) => songs,
        Err(err) => {
            error!("Failed to load offline Rediscover feed: {:?}", err);
            return;
        }
    };

    if rediscover_songs.is_empty() || fetch_generation.load(Ordering::SeqCst) != generation {
        return;
    }

    let state_manager_ui = state_manager.clone();
    let generation_ui = Arc::clone(fetch_generation);
    let _ = main_window_weak.upgrade_in_event_loop(move |main_window| {
        if generation_ui.load(Ordering::SeqCst) != generation {
            return;
        }
        set_rediscover_feed(&main_window, &state_manager_ui, rediscover_songs);
    });
}

/// Requests recommendations from a single extension with a 12-second timeout.
#[tracing::instrument(level = "debug", skip_all)]
async fn fetch_extension_recommendations(
    extension: &Extension,
    refresh: bool,
    exclude_song_ids: Vec<String>,
    exclude_titles_artists: Vec<String>,
) -> Result<Vec<Song>, UiError> {
    let request = RequestedRecommendationsRequest {
        refresh,
        related_songs: vec![],
        context: Some(RecommendationContext::Explore as i32),
        exclude_song_ids,
        exclude_titles_artists,
        limit: Some(EXPLORE_RECOMMENDATION_LIMIT),
    };
    match timeout(
        EXPLORE_RECOMMENDATION_TIMEOUT,
        extension.get_recommendations(request),
    )
    .await
    {
        Ok(Ok(response)) => Ok(response.songs),
        Ok(Err(err)) => Err(err.into()),
        Err(_) => {
            warn!(
                "Timed out fetching Explore recommendations from extension '{}'",
                extension.get_package_name()
            );
            Ok(Vec::new())
        }
    }
}

/// Generates the built-in Taste Explorer feed from local listening history and
/// preferences.
#[tracing::instrument(level = "debug", skip_all)]
async fn fetch_taste_explorer_recommendations(
    state_manager: StateManager,
) -> (ExtensionDetail, Result<Vec<Song>, UiError>) {
    let songs = state_manager
        .get_recommendation_service()
        .get_explore_recommendations(
            &state_manager.get_database(),
            &state_manager.get_preference_config(),
        )
        .await;
    let detail = ExtensionDetail {
        name: "Taste Explorer".to_string(),
        package_name: PROVIDER_KEY_TASTE_EXPLORER.to_string(),
        ..Default::default()
    };
    (detail, Ok(songs))
}

/// Dispatches a blended `For You` song wave to the UI thread if still current.
#[tracing::instrument(level = "debug", skip_all)]
fn dispatch_for_you_wave(
    main_window_weak: &Weak<MainWindow>,
    state_manager: &StateManager,
    fetch_generation: &Arc<AtomicU64>,
    generation: u64,
    wave: Vec<Song>,
) {
    if wave.is_empty() {
        return;
    }
    let state_manager_ui = state_manager.clone();
    let generation_ui = Arc::clone(fetch_generation);
    let _ = main_window_weak.upgrade_in_event_loop(move |main_window| {
        if generation_ui.load(Ordering::SeqCst) != generation {
            return;
        }
        append_for_you_songs(&main_window, &state_manager_ui, wave);
    });
}

/// Filters a single provider response, updates `For You` wave state, and
/// dispatches UI updates.
#[tracing::instrument(level = "debug", skip_all)]
fn handle_provider_result(
    main_window_weak: &Weak<MainWindow>,
    state_manager: &StateManager,
    fetch_generation: &Arc<AtomicU64>,
    generation: u64,
    suppression: &SuppressionState,
    wave_state: &mut ForYouWaveState,
    detail: ExtensionDetail,
    result: Result<Vec<Song>, UiError>,
) {
    let songs = match result {
        Ok(songs) => songs,
        Err(err) => {
            error!(
                "Failed to fetch recommendations from provider '{}': {:?}",
                detail.package_name, err
            );
            return;
        }
    };

    let mut filtered: Vec<Song> = songs
        .into_iter()
        .filter(|song| !is_song_suppressed(song, &suppression.id_set, &suppression.key_set))
        .collect();
    if filtered.is_empty() {
        return;
    }

    if detail.package_name != PROVIDER_KEY_TASTE_EXPLORER {
        tag_extension_songs(&mut filtered, Some(detail.package_name.as_str()));
    }
    let late_for_you = wave_state.ingest_provider_songs(filtered.clone());
    let state_manager_ui = state_manager.clone();
    let generation_ui = Arc::clone(fetch_generation);
    let _ = main_window_weak.upgrade_in_event_loop(move |main_window| {
        if generation_ui.load(Ordering::SeqCst) != generation {
            return;
        }
        if !late_for_you.is_empty() {
            append_for_you_songs(&main_window, &state_manager_ui, late_for_you);
        }
        append_recommendation(&main_window, &state_manager_ui, (detail, filtered));
    });
}

/// Streams Taste Explorer and recommendation extensions, flushing the initial
/// `For You` blend wave on deadline or stream completion.
#[tracing::instrument(level = "debug", skip_all)]
async fn stream_provider_recommendations(
    main_window_weak: &Weak<MainWindow>,
    state_manager: &StateManager,
    fetch_generation: &Arc<AtomicU64>,
    generation: u64,
    suppression: &SuppressionState,
    refresh: bool,
) -> bool {
    let extensions = state_manager
        .get_extension_handler()
        .get_extensions_with_scope(ExtensionProviderScope::Recommendations)
        .await;
    let mut wave_state =
        ForYouWaveState::new(suppression.id_set.clone(), suppression.key_set.clone());

    let extension_stream = extensions.with(|extension| {
        let exclude_ids = suppression.wire_exclude_ids.clone();
        let exclude_keys = suppression.wire_exclude_keys.clone();
        async move {
            let result =
                fetch_extension_recommendations(&extension, refresh, exclude_ids, exclude_keys)
                    .await;
            (extension.get_extension_detail(), result)
        }
        .in_current_span()
    });
    let taste_explorer_stream = Box::pin(stream::once(
        fetch_taste_explorer_recommendations(state_manager.clone()).in_current_span(),
    ));
    let mut provider_stream = stream::select(taste_explorer_stream, extension_stream);

    loop {
        let next_item = if let Some(deadline) = wave_state.blend_deadline {
            let timer = sleep_until(deadline);
            pin!(timer);
            select! {
                item = provider_stream.next() => Some(item),
                () = &mut timer => None,
            }
        } else {
            Some(provider_stream.next().await)
        };

        if fetch_generation.load(Ordering::SeqCst) != generation {
            return false;
        }

        match next_item {
            None => {
                let initial_wave = wave_state.flush_pending();
                dispatch_for_you_wave(
                    main_window_weak,
                    state_manager,
                    fetch_generation,
                    generation,
                    initial_wave,
                );
            }
            Some(None) => {
                let remaining_wave = wave_state.flush_pending();
                dispatch_for_you_wave(
                    main_window_weak,
                    state_manager,
                    fetch_generation,
                    generation,
                    remaining_wave,
                );
                return true;
            }
            Some(Some((detail, result))) => {
                handle_provider_result(
                    main_window_weak,
                    state_manager,
                    fetch_generation,
                    generation,
                    suppression,
                    &mut wave_state,
                    detail,
                    result,
                );
            }
        }
    }
}

/// Runs the background Explore fetch pipeline and clears loading state when
/// complete.
#[tracing::instrument(level = "debug", skip_all)]
async fn run_explore_fetch(
    main_window_weak: Weak<MainWindow>,
    state_manager: StateManager,
    fetch_generation: Arc<AtomicU64>,
    generation: u64,
    refresh: bool,
) {
    let now_ts = current_unix_timestamp();
    let suppression = load_suppression_state(&state_manager, now_ts).await;
    load_and_dispatch_rediscover(
        &main_window_weak,
        &state_manager,
        &fetch_generation,
        generation,
        now_ts,
    )
    .await;

    let completed = stream_provider_recommendations(
        &main_window_weak,
        &state_manager,
        &fetch_generation,
        generation,
        &suppression,
        refresh,
    )
    .await;
    if !completed {
        return;
    }

    let generation_done = Arc::clone(&fetch_generation);
    let _ = main_window_weak.upgrade_in_event_loop(move |main_window| {
        if generation_done.load(Ordering::SeqCst) != generation {
            return;
        }
        main_window
            .global::<ExplorePageProps>()
            .set_is_loading(false);
        sync_active_feed(&main_window, true);
    });
}

/// Starts a generation-guarded Explore fetch (offline Rediscover first, then
/// streaming providers).
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn start_fetch(
    main_window_weak: Weak<MainWindow>,
    state_manager: StateManager,
    fetch_generation: Arc<AtomicU64>,
    refresh: bool,
) {
    let generation = fetch_generation.fetch_add(1, Ordering::SeqCst) + 1;
    if refresh {
        state_manager
            .get_recommendation_service()
            .invalidate_cache();
    }
    if let Some(main_window) = main_window_weak.upgrade() {
        let props = main_window.global::<ExplorePageProps>();
        props.set_provider_recommendations(ModelRc::default());
        props.set_active_songs(ModelRc::default());
        props.set_is_loading(true);
    }

    tokio::spawn(
        run_explore_fetch(
            main_window_weak,
            state_manager,
            fetch_generation,
            generation,
            refresh,
        )
        .in_current_span(),
    );
}
