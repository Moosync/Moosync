use std::{
    cell::RefCell,
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use slint::{ComponentHandle, Image, Model, ModelRc, Timer};
use songs_proto::moosync::types::Song;
use state_manager::StateManager;
use tracing::Instrument;
use types::{prelude::SongsExt, subscription::CancelHandle};

use crate::{
    AppCallbacks, ContextMenuCallbacks, MainWindow, QueuePageProps, SongModel,
    main_content::playlists::PlaylistsPageHandler,
    pages::PageHandler,
    utils::{
        IntoVec, LazySongVecModel, build_queue_context_menu_items, dispatch_song_context_action,
        generate_blurred_cover_disk_cache, load_image, make_lazy_song_model, save_queue,
    },
};

pub struct QueuePageHandler {
    main_window: MainWindow,
    state_manager: StateManager,
    cancel_handles: Arc<Mutex<Vec<CancelHandle>>>,
    hide_timer: RefCell<Timer>,
    is_visible: Arc<Mutex<bool>>,
}

impl QueuePageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(main_window: &MainWindow, state_manager: &StateManager) -> Self {
        Self {
            main_window: main_window.clone_strong(),
            state_manager: state_manager.clone(),
            cancel_handles: Arc::new(Mutex::new(Vec::new())),
            hide_timer: RefCell::new(slint::Timer::default()),
            is_visible: Arc::new(Mutex::new(false)),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn register_ui_callbacks(&self) {
        let state_manager = self.state_manager.clone();

        let mw_weak_play = self.main_window.as_weak();
        let sm_play = state_manager.clone();
        self.main_window
            .global::<AppCallbacks>()
            .on_play_queue_index(move |idx| {
                tracing::debug!("Queue action: play_queue_index({})", idx);
                if let Some(main_window) = mw_weak_play.upgrade() {
                    main_window.global::<QueuePageProps>().set_active_idx(idx);
                }
                let state_manager = sm_play.clone();
                tokio::spawn(
                    async move {
                        let player_handler = state_manager.get_player_handler();
                        player_handler.play_index(idx as usize).await;
                    }
                    .instrument(tracing::debug_span!("slint_cb_on_play_queue_index")),
                );
            });

        let sm_rem = state_manager.clone();
        self.main_window
            .global::<AppCallbacks>()
            .on_remove_from_queue(move |idx| {
                tracing::debug!("Queue action: remove_from_queue({})", idx);
                let state_manager = sm_rem.clone();
                tokio::spawn(
                    async move {
                        let player_handler = state_manager.get_player_handler();
                        player_handler.remove_from_queue(idx as usize).await;
                    }
                    .instrument(tracing::debug_span!("slint_cb_on_remove_from_queue")),
                );
            });

        let sm_autoplay_play = state_manager.clone();
        self.main_window
            .global::<AppCallbacks>()
            .on_play_autoplay_index(move |idx| {
                tracing::debug!("Queue action: play_autoplay_index({})", idx);
                let state_manager = sm_autoplay_play.clone();
                tokio::spawn(
                    async move {
                        let player_handler = state_manager.get_player_handler();
                        player_handler.play_autoplay_index(idx as usize).await;
                    }
                    .instrument(tracing::debug_span!("slint_cb_on_play_autoplay_index")),
                );
            });

        let sm_autoplay_rem = state_manager.clone();
        self.main_window
            .global::<AppCallbacks>()
            .on_remove_from_autoplay_queue(move |idx| {
                tracing::debug!("Queue action: remove_from_autoplay_queue({})", idx);
                let player_handler = sm_autoplay_rem.get_player_handler();
                player_handler
                    .autoplay
                    .take_at(idx as usize, HashSet::new());
            });

        let sm_clear = state_manager.clone();
        self.main_window
            .global::<AppCallbacks>()
            .on_clear_queue(move || {
                tracing::debug!("Queue action: clear_queue");
                let state_manager = sm_clear.clone();
                tokio::spawn(
                    async move {
                        let player_handler = state_manager.get_player_handler();
                        player_handler.clear_queue().await;
                    }
                    .instrument(tracing::debug_span!("slint_cb_on_clear_queue")),
                );
            });

        let sm_move = state_manager.clone();
        self.main_window
            .global::<AppCallbacks>()
            .on_move_queue_item(move |from_idx_str, to_idx| {
                let state_manager = sm_move.clone();
                if let Some(autoplay_str) = from_idx_str.strip_prefix("autoplay:") {
                    match autoplay_str.parse::<usize>() {
                        Ok(autoplay_idx) => {
                            tracing::debug!(
                                "Queue action: move_autoplay_to_queue from {} to {}",
                                autoplay_idx,
                                to_idx
                            );
                            tokio::spawn(
                                async move {
                                    let player_handler = state_manager.get_player_handler();
                                    player_handler
                                        .move_autoplay_to_queue(autoplay_idx, to_idx as usize);
                                }
                                .instrument(tracing::debug_span!(
                                    "slint_cb_on_move_autoplay_to_queue"
                                )),
                            );
                        }
                        Err(e) => {
                            tracing::error!(
                                "Failed to parse autoplay from_idx '{}': {:?}",
                                from_idx_str,
                                e
                            );
                        }
                    }
                    return;
                }

                match from_idx_str.parse::<usize>() {
                    Ok(from_idx) => {
                        tracing::debug!(
                            "Queue action: move_queue_item from {} to {}",
                            from_idx,
                            to_idx
                        );
                        tokio::spawn(
                            async move {
                                let player_handler = state_manager.get_player_handler();
                                player_handler
                                    .player_data
                                    .reorder(from_idx, to_idx as usize);
                            }
                            .instrument(tracing::debug_span!("slint_cb_on_move_queue_item")),
                        );
                    }
                    Err(e) => {
                        tracing::error!("Failed to parse from_idx '{}': {:?}", from_idx_str, e);
                    }
                }
            });

        self.main_window
            .global::<AppCallbacks>()
            .on_is_autoplay_transfer(|data| data.starts_with("autoplay:"));

        let sm_autoplay_move = state_manager.clone();
        self.main_window
            .global::<AppCallbacks>()
            .on_move_autoplay_item(move |from_idx_str, to_idx| {
                let raw = from_idx_str
                    .strip_prefix("autoplay:")
                    .unwrap_or(&from_idx_str);
                match raw.parse::<usize>() {
                    Ok(from_idx) => {
                        tracing::debug!(
                            "Queue action: move_autoplay_item from {} to {}",
                            from_idx,
                            to_idx
                        );
                        let player_handler = sm_autoplay_move.get_player_handler();
                        player_handler.autoplay.move_item(from_idx, to_idx as usize);
                    }
                    Err(e) => {
                        tracing::error!(
                            "Failed to parse autoplay from_idx '{}': {:?}",
                            from_idx_str,
                            e
                        );
                    }
                }
            });

        let mw_weak_save = self.main_window.as_weak();
        let sm_save = state_manager.clone();
        self.main_window
            .global::<AppCallbacks>()
            .on_save_queue_as_playlist(move |name, desc, cover, song_models| {
                tracing::debug!(
                    "Queue action: save_queue_as_playlist '{}' ('{}')",
                    name,
                    desc
                );
                let name_str = name.to_string();
                let desc_str = desc.to_string();
                let cover_str = cover.to_string();
                let songs: Vec<Song> = song_models.into_vec().into_iter().map(Song::from).collect();
                let weak = mw_weak_save.clone();
                let state_manager = sm_save.clone();
                tokio::spawn(
                    async move {
                        save_queue(&state_manager, name_str, desc_str, cover_str, songs).await;
                        PlaylistsPageHandler::refresh_playlists(weak, state_manager).await;
                    }
                    .instrument(tracing::debug_span!("slint_cb_on_save_queue_as_playlist")),
                );
            });

        self.main_window
            .global::<AppCallbacks>()
            .on_string_to_transfer(slint::DataTransfer::from);

        self.main_window
            .global::<AppCallbacks>()
            .on_transfer_to_string(move |transfer| transfer.plain_text().unwrap_or_default());

        self.main_window
            .global::<AppCallbacks>()
            .on_get_active_lyric_index(move |lines, current_ms| {
                lines
                    .iter()
                    .take_while(|line| line.time_ms <= current_ms)
                    .count() as i32
                    - 1
            });

        let mw_weak_offset = self.main_window.as_weak();
        let sm_offset = state_manager.clone();
        self.main_window
            .global::<AppCallbacks>()
            .on_set_lyrics_offset(move |offset_ms| {
                if let Some(main_window) = mw_weak_offset.upgrade() {
                    main_window
                        .global::<QueuePageProps>()
                        .set_lyrics_offset_ms(offset_ms);
                }
                let state_manager = sm_offset.clone();
                tokio::spawn(
                    async move {
                        let Some(song_id) = state_manager
                            .get_player_handler()
                            .player_data
                            .current_song()
                            .and_then(|s| s.get_id().map(|id| id.into_owned()))
                        else {
                            return;
                        };
                        let db = state_manager.get_database();
                        if let Ok(Some(mut lyrics)) = db.get_lyrics(&song_id).await {
                            let seconds = (offset_ms / 1000) as i64;
                            let nanos = (offset_ms % 1000) * 1_000_000;
                            lyrics.offset =
                                Some(songs_proto::duration_proto::google::protobuf::Duration {
                                    seconds,
                                    nanos,
                                });
                            if let Err(e) = db.update_lyrics(&song_id, &lyrics).await {
                                tracing::error!("Failed to persist lyrics offset: {:?}", e);
                            }
                        }
                    }
                    .instrument(tracing::debug_span!("slint_cb_on_set_lyrics_offset")),
                );
            });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn fetch_initial_state(state_manager: StateManager, main_window_weak: slint::Weak<MainWindow>) {
        tokio::spawn(
            async move {
                let player_handler = state_manager.get_player_handler();
                let queue = player_handler.player_data.get_queue().to_vec();
                let autoplay_queue = player_handler.autoplay.get_queue();
                let current_song = player_handler.player_data.current_song();
                let active_idx = if current_song.is_some() {
                    player_handler.player_data.get_current_idx() as i32
                } else {
                    -1
                };
                let cache_dir = state_manager.get_cache_dir();
                let blurred_path =
                    Self::resolve_blurred_cover(current_song.as_ref(), &cache_dir).await;

                let mw_weak_ui = main_window_weak.clone();
                let sm_ui = state_manager.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(main_window) = mw_weak_ui.upgrade() {
                        Self::update_ui_queue(&main_window, &sm_ui, queue);
                        Self::update_ui_autoplay_queue(&main_window, &sm_ui, autoplay_queue);
                        main_window
                            .global::<QueuePageProps>()
                            .set_active_idx(active_idx);
                        Self::update_ui_blurred_cover(&main_window, &blurred_path);
                    }
                });

                Self::fetch_and_update_lyrics(state_manager, main_window_weak, current_song);
            }
            .in_current_span(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn resolve_blurred_cover(
        song: Option<&Song>,
        cache_dir: &std::path::Path,
    ) -> Option<PathBuf> {
        let (song_id, cover_path) = match song {
            Some(s) => (
                s.get_id().unwrap_or_default(),
                s.get_cover_high()
                    .or_else(|| s.get_cover_low())
                    .unwrap_or_default(),
            ),
            None => ("".into(), "".into()),
        };
        generate_blurred_cover_disk_cache(&song_id, &cover_path, cache_dir).await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn register_player_callbacks(
        state_manager: StateManager,
        main_window_weak: slint::Weak<MainWindow>,
        cancel_handles: Arc<Mutex<Vec<types::subscription::CancelHandle>>>,
    ) {
        tokio::spawn(
            async move {
                let player_handler = state_manager.get_player_handler();
                let cache_dir = state_manager.get_cache_dir();
                let mut handles = Vec::new();

                // Song changed listener to update blurred cover background and
                // lyrics
                let mw_weak_song = main_window_weak.clone();
                let cache_dir_events = cache_dir.clone();
                let player_handler_song = state_manager.get_player_handler();
                let sm_song = state_manager.clone();
                let ch_song = player_handler
                    .player_data
                    .on_song_changed
                    .listen(move |song| {
                        let mw_weak = mw_weak_song.clone();
                        let cache_dir = cache_dir_events.clone();
                        let active_idx = if song.is_some() {
                            player_handler_song.player_data.get_current_idx() as i32
                        } else {
                            -1
                        };

                        Self::fetch_and_update_lyrics(
                            sm_song.clone(),
                            mw_weak.clone(),
                            song.clone(),
                        );

                        tokio::spawn(
                            async move {
                                let blurred_path =
                                    Self::resolve_blurred_cover(song.as_ref(), &cache_dir).await;

                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(main_window) = mw_weak.upgrade() {
                                        main_window
                                            .global::<QueuePageProps>()
                                            .set_active_idx(active_idx);
                                        Self::update_ui_blurred_cover(&main_window, &blurred_path);
                                    }
                                });
                            }
                            .in_current_span(),
                        );
                    });
                handles.push(ch_song);

                let mw_weak_queue = main_window_weak.clone();
                let player_handler_queue = state_manager.get_player_handler();
                let sm_queue = state_manager.clone();
                let ch_queue = player_handler
                    .player_data
                    .on_queue_updated
                    .listen(move |queue| {
                        let mw_weak = mw_weak_queue.clone();
                        let active_idx =
                            if player_handler_queue.player_data.current_song().is_some() {
                                player_handler_queue.player_data.get_current_idx() as i32
                            } else {
                                -1
                            };
                        let sm_ui = sm_queue.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(main_window) = mw_weak.upgrade() {
                                Self::update_ui_queue(&main_window, &sm_ui, queue);
                                main_window
                                    .global::<QueuePageProps>()
                                    .set_active_idx(active_idx);
                            }
                        });
                    });
                handles.push(ch_queue);

                let mw_weak_autoplay = main_window_weak.clone();
                let sm_autoplay = state_manager.clone();
                let ch_autoplay = player_handler
                    .autoplay
                    .on_queue_updated
                    .listen(move |queue| {
                        let mw_weak = mw_weak_autoplay.clone();
                        let sm_ui = sm_autoplay.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(main_window) = mw_weak.upgrade() {
                                Self::update_ui_autoplay_queue(&main_window, &sm_ui, queue);
                            }
                        });
                    });
                handles.push(ch_autoplay);

                *cancel_handles.lock().unwrap() = handles;
            }
            .in_current_span(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn update_ui_queue(
        main_window: &MainWindow,
        state_manager: &StateManager,
        queue: Vec<Song>,
    ) {
        let props = main_window.global::<QueuePageProps>();
        let song_models: Vec<SongModel> = queue.into_iter().map(Into::into).collect();
        if let Some(lazy_model) = props
            .get_queue()
            .as_any()
            .downcast_ref::<LazySongVecModel<SongModel>>()
        {
            lazy_model.sync_items(song_models);
        } else {
            let model = make_lazy_song_model(main_window, state_manager, song_models);
            props.set_queue(model);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn update_ui_autoplay_queue(
        main_window: &MainWindow,
        state_manager: &StateManager,
        queue: Vec<Song>,
    ) {
        let props = main_window.global::<QueuePageProps>();
        let song_models: Vec<SongModel> = queue.into_iter().map(Into::into).collect();
        if let Some(lazy_model) = props
            .get_autoplay_queue()
            .as_any()
            .downcast_ref::<LazySongVecModel<SongModel>>()
        {
            lazy_model.sync_items(song_models);
        } else {
            let model = make_lazy_song_model(main_window, state_manager, song_models);
            props.set_autoplay_queue(model);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn update_ui_blurred_cover(
        main_window: &MainWindow,
        blurred_path: &Option<PathBuf>,
    ) {
        let blurred_cover = blurred_path.as_deref().map(load_image).unwrap_or_default();
        main_window
            .global::<QueuePageProps>()
            .set_blurred_cover(blurred_cover);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn update_ui_lyrics(
        main_window: &MainWindow,
        lyrics: Option<songs_proto::moosync::types::Lyrics>,
    ) {
        let props = main_window.global::<QueuePageProps>();
        props.set_lyrics_loading(false);
        match lyrics {
            Some(l) if !l.lines.is_empty() => {
                let lines: Vec<crate::LyricLineModel> = l
                    .lines
                    .into_iter()
                    .map(|line| crate::LyricLineModel {
                        text: line.text.into(),
                        time_ms: line.time_ms as i32,
                    })
                    .collect();
                let offset_ms = l
                    .offset
                    .as_ref()
                    .map(|d| (d.seconds * 1000 + (d.nanos / 1_000_000) as i64) as i32)
                    .unwrap_or(0);
                props.set_has_lyrics(true);
                props.set_is_synced(l.is_synced);
                props.set_lyrics_offset_ms(offset_ms);
                props.set_lyrics_lines(slint::ModelRc::new(slint::VecModel::from(lines)));
            }
            _ => {
                props.set_has_lyrics(false);
                props.set_is_synced(false);
                props.set_lyrics_offset_ms(0);
                props.set_lyrics_lines(slint::ModelRc::default());
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn fetch_and_update_lyrics(
        state_manager: StateManager,
        main_window_weak: slint::Weak<MainWindow>,
        song: Option<Song>,
    ) {
        let Some(song) = song else {
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(main_window) = main_window_weak.upgrade() {
                    Self::update_ui_lyrics(&main_window, None);
                }
            });
            return;
        };

        let mw_weak = main_window_weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(main_window) = mw_weak.upgrade() {
                main_window
                    .global::<QueuePageProps>()
                    .set_lyrics_loading(true);
            }
        });

        tokio::spawn(
            async move {
                let lyrics = crate::utils::fetch_song_lyrics(&state_manager, &song).await;
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(main_window) = main_window_weak.upgrade() {
                        Self::update_ui_lyrics(&main_window, lyrics);
                    }
                });
            }
            .in_current_span(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn register_context_menu_callbacks(&self) {
        let main_window_weak = self.main_window.as_weak();
        let state_manager = self.state_manager.clone();

        self.main_window
            .global::<ContextMenuCallbacks>()
            .on_get_queue_menu_items(move |song_models, idx| {
                let Some(main_window) = main_window_weak.upgrade() else {
                    return ModelRc::default();
                };

                build_queue_context_menu_items(
                    &main_window,
                    state_manager.clone(),
                    &song_models,
                    idx,
                )
            });

        let main_window_weak = self.main_window.as_weak();
        let state_manager = self.state_manager.clone();
        self.main_window
            .global::<ContextMenuCallbacks>()
            .on_queue_action(move |song_models, idx, action_id| {
                if action_id == "play_now" {
                    let queue_idx = idx as usize;
                    let state_manager = state_manager.clone();
                    tokio::spawn(
                        async move {
                            let player = state_manager.get_player_handler();
                            player.play_index(queue_idx).await;
                        }
                        .instrument(tracing::debug_span!("slint_cb_on_queue_action_play_now")),
                    );
                    return;
                }

                if action_id == "remove_from_queue" {
                    let queue_idx = idx as usize;
                    let state_manager = state_manager.clone();
                    tokio::spawn(
                        async move {
                            let player = state_manager.get_player_handler();
                            player.remove_from_queue(queue_idx).await;
                        }
                        .instrument(tracing::debug_span!(
                            "slint_cb_on_queue_action_remove_from_queue"
                        )),
                    );
                    return;
                }

                dispatch_song_context_action(
                    &main_window_weak,
                    &state_manager,
                    &song_models,
                    action_id.as_str(),
                );
            });
    }

    #[cfg(test)]
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn is_visible(&self) -> bool { *self.is_visible.lock().unwrap() }

    #[cfg(test)]
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn clear_queue_ui(&self) {
        if !*self.is_visible.lock().unwrap() {
            let mut handles = self.cancel_handles.lock().unwrap();
            for handle in handles.drain(..) {
                handle.cancel();
            }

            self.main_window
                .global::<QueuePageProps>()
                .set_queue(slint::ModelRc::default());
            self.main_window
                .global::<QueuePageProps>()
                .set_autoplay_queue(slint::ModelRc::default());
            self.main_window
                .global::<QueuePageProps>()
                .set_active_idx(-1);
            self.main_window
                .global::<QueuePageProps>()
                .set_blurred_cover(Image::default());
        }
    }
}

impl PageHandler for QueuePageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn initialize(&self) {
        self.register_ui_callbacks();
        self.register_context_menu_callbacks();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_show(&self) {
        *self.is_visible.lock().unwrap() = true;
        self.hide_timer.borrow().stop();

        {
            let mut handles = self.cancel_handles.lock().unwrap();
            for handle in handles.drain(..) {
                handle.cancel();
            }
        }

        Self::fetch_initial_state(self.state_manager.clone(), self.main_window.as_weak());
        Self::register_player_callbacks(
            self.state_manager.clone(),
            self.main_window.as_weak(),
            self.cancel_handles.clone(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_hide(&self) {
        *self.is_visible.lock().unwrap() = false;

        let main_window_weak = self.main_window.as_weak();
        let cancel_handles = self.cancel_handles.clone();
        let is_visible = self.is_visible.clone();

        self.hide_timer.borrow().start(
            slint::TimerMode::SingleShot,
            std::time::Duration::from_millis(250),
            move || {
                if !*is_visible.lock().unwrap() {
                    let mut handles = cancel_handles.lock().unwrap();
                    for handle in handles.drain(..) {
                        handle.cancel();
                    }

                    if let Some(main_window) = main_window_weak.upgrade() {
                        main_window
                            .global::<QueuePageProps>()
                            .set_queue(slint::ModelRc::default());
                        main_window
                            .global::<QueuePageProps>()
                            .set_autoplay_queue(slint::ModelRc::default());
                        main_window.global::<QueuePageProps>().set_active_idx(-1);
                        main_window
                            .global::<QueuePageProps>()
                            .set_blurred_cover(Image::default());
                    }
                }
            },
        );
    }
}
