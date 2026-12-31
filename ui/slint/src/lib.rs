#![recursion_limit = "256"]

// Manually find the generated files since bazel doesn't set vars for slint
// slint::include_modules!();
include!(concat!(env!("OUT_DIR"), "/app.rs"));

#[cfg(target_os = "android")]
use std::sync::OnceLock;
#[cfg(not(target_os = "ios"))]
use std::thread::available_parallelism;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use extensions_proto::moosync::types::{
    PlayerEvent as PlayerEventMessage, player_event::Event as PlayerEvent,
};
use player_proto::moosync::types::RepeatMode;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use preferences::keys::MINIMIZE_TO_TRAY;
use preferences::keys::PreferenceItemExt;
use slint::{Image, Model, ModelRc, VecModel};
use songs_proto::moosync::types::{GetSongOptions, PlaybackSource, Playlist, Song};
use state_manager::{StateManager, playlist_cache};
#[cfg(not(target_os = "ios"))]
use tokio::runtime::Builder;
#[cfg(target_os = "android")]
use tokio::runtime::Runtime;
#[cfg(not(target_os = "ios"))]
use tracing::debug;
use tracing::{Instrument, trace};
use types::{
    debounce::DebounceHandle,
    prelude::{SongsExt, format_duration},
};

#[cfg(target_os = "android")]
use crate::utils::android::get_android_context;
use crate::{
    pages::{NavigationManager, PageLifecycleManager},
    utils::{
        find_cached_or_local_image, load_image, load_or_fetch_image, playback_source_for_page,
        record_playlist_adds, resolve_image, update_lazy_model_item,
    },
};

pub mod accounts;
#[cfg(test)]
mod accounts_test;
#[cfg(target_os = "android")]
mod android_bridge;
pub mod error;
#[cfg(target_os = "ios")]
mod ios;
mod main_content;
mod pages;
pub mod settings;
#[cfg(not(target_os = "android"))]
pub mod test_utils;
pub mod updater;
pub mod utils;
pub mod widevine;
mod window_info;

#[cfg(test)]
mod lib_test;
#[cfg(test)]
mod pages_test;
#[cfg(test)]
mod updater_test;
#[cfg(test)]
mod widevine_test;
#[cfg(test)]
mod window_info_test;

#[cfg(target_os = "ios")]
pub use ios::run;
pub use window_info::{WINDOW_EVENTS, WindowEvents};

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tracing::instrument(level = "debug", skip_all)]
pub fn run() {
    let threads = available_parallelism()
        .map(|parallelism| parallelism.get().clamp(2, 4))
        .unwrap_or(4);

    let runtime = Builder::new_multi_thread()
        .worker_threads(threads)
        .max_blocking_threads(threads * 2)
        .enable_all()
        .build()
        .expect("Failed to build Tokio runtime");

    let _guard = runtime.enter();

    setup_tracing();
    debug!("Starting Moosync...");

    let main_window = MainWindow::new().unwrap();
    let state_manager = StateManager::new().expect("StateManager::new failed");

    setup_ui(&main_window, &state_manager);
    let _tray = setup_tray(&main_window, &state_manager);

    runtime.block_on(
        async {
            state_manager.setup().await;
        }
        .in_current_span(),
    );

    settings::apply_saved_language(&state_manager);

    main_window.show().unwrap();

    runtime.block_on(
        async {
            state_manager.delayed_setup().await;
        }
        .in_current_span(),
    );

    setup_signal_handlers();

    slint::run_event_loop().unwrap();

    runtime.block_on(
        async {
            state_manager.shutdown().await;
        }
        .in_current_span(),
    );
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tracing::instrument(level = "debug", skip_all)]
fn setup_signal_handlers() {
    tokio::spawn(
        async move {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{SignalKind, signal};
                match signal(SignalKind::terminate()) {
                    Ok(mut sigterm) => {
                        tokio::select! {
                            res = tokio::signal::ctrl_c() => {
                                if let Err(e) = res {
                                    tracing::error!("Failed to listen for ctrl_c: {:?}", e);
                                    return;
                                }
                            }
                            _ = sigterm.recv() => {}
                        }
                    }
                    Err(e) => {
                        tracing::error!("Failed to register SIGTERM handler: {:?}", e);
                        if let Err(err) = tokio::signal::ctrl_c().await {
                            tracing::error!("Failed to listen for ctrl_c: {:?}", err);
                            return;
                        }
                    }
                }
            }

            #[cfg(not(unix))]
            {
                if let Err(e) = tokio::signal::ctrl_c().await {
                    tracing::error!("Failed to listen for ctrl_c: {:?}", e);
                    return;
                }
            }

            tracing::info!("Received termination signal, shutting down...");
            if let Err(e) = slint::quit_event_loop() {
                tracing::error!("Failed to quit Slint event loop: {:?}", e);
            }
        }
        .in_current_span(),
    );
}

#[cfg(target_os = "android")]
static TOKIO_RUNTIME: OnceLock<Runtime> = OnceLock::new();

#[cfg(target_os = "android")]
static STATE_MANAGER: OnceLock<StateManager> = OnceLock::new();

#[cfg(target_os = "android")]
#[tracing::instrument(level = "debug", skip_all)]
pub fn run() {
    let is_first_run = TOKIO_RUNTIME.get().is_none();
    let runtime = TOKIO_RUNTIME.get_or_init(|| {
        let threads = available_parallelism()
            .map(|parallelism| parallelism.get().clamp(2, 4))
            .unwrap_or(4);

        Builder::new_multi_thread()
            .worker_threads(threads)
            .max_blocking_threads(threads * 2)
            .enable_all()
            .build()
            .expect("Failed to build Tokio runtime")
    });

    let _guard = runtime.enter();

    if is_first_run {
        setup_tracing();
        debug!("Starting Moosync Android...");
    }

    let android_context = get_android_context();

    let state_manager = STATE_MANAGER
        .get_or_init(|| StateManager::new(android_context).expect("StateManager::new failed"));

    let main_window = MainWindow::new().unwrap();
    android_bridge::set_main_window(&main_window);

    setup_ui(&main_window, state_manager);

    if is_first_run {
        runtime.block_on(
            async {
                state_manager.setup().await;
            }
            .in_current_span(),
        );

        settings::apply_saved_language(state_manager);
    }

    main_window.show().unwrap();

    if is_first_run {
        runtime.block_on(
            async {
                state_manager.delayed_setup().await;
            }
            .in_current_span(),
        );
    }

    slint::run_event_loop().unwrap();
}

static TOAST_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Shows a temporary toast banner near the bottom of the window for 2.5
/// seconds. Calling it again replaces the message and resets the timer.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn show_toast(main_window_weak: &slint::Weak<MainWindow>, message: String) {
    let generation = TOAST_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let weak_show = main_window_weak.clone();
    let _ = weak_show.upgrade_in_event_loop(move |window| {
        let toast = window.global::<ToastState>();
        toast.set_message(message.into());
        toast.set_visible(true);
    });

    let weak_hide = main_window_weak.clone();
    tokio::spawn(
        async move {
            tokio::time::sleep(Duration::from_millis(2500)).await;
            if TOAST_GENERATION.load(Ordering::SeqCst) == generation {
                let _ = weak_hide.upgrade_in_event_loop(move |window| {
                    window.global::<ToastState>().set_visible(false);
                });
            }
        }
        .in_current_span(),
    );
}

#[tracing::instrument(level = "debug", skip_all)]
fn format_queue_toast_message(songs: &[Song], verb: &str) -> String {
    if songs.len() == 1 {
        let title = songs[0].get_title().unwrap_or_default();
        if title.is_empty() {
            return format!("{verb} 1 song to queue");
        }
        return format!("{verb} \"{title}\" to queue");
    }
    format!("{verb} {} songs to queue", songs.len())
}

#[tracing::instrument(level = "debug", skip_all)]
fn setup_resize(main_window: &MainWindow) {
    let window = main_window.window();
    let scale = window.scale_factor();
    let width = (window.size().width as f32 / scale) as usize;
    let height = (window.size().height as f32 / scale) as usize;
    WINDOW_EVENTS.with(|we| we.set_last_size(width, height));

    let main_window_weak = main_window.as_weak();
    crate::slint_cb!(
        trace,
        main_window.global::<AppCallbacks>(),
        on_resize,
        move || {
            if let Some(main_window) = main_window_weak.upgrade() {
                main_window
                    .global::<WindowInfo>()
                    .set_is_maximized(main_window.window().is_maximized());
                WINDOW_EVENTS.with(|we| we.trigger_resize(main_window.window()));
            }
        }
    );
}

#[tracing::instrument(level = "debug", skip_all)]
fn setup_window_controls(main_window: &MainWindow) {
    main_window
        .global::<WindowInfo>()
        .set_is_maximized(main_window.window().is_maximized());

    let main_window_weak = main_window.as_weak();
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_window_minimize,
        move || {
            if let Some(main_window) = main_window_weak.upgrade() {
                main_window.window().set_minimized(true);
            }
        }
    );

    let main_window_weak = main_window.as_weak();
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_window_toggle_maximize,
        move || {
            if let Some(main_window) = main_window_weak.upgrade() {
                let window = main_window.window();
                let next_maximized = !window.is_maximized();
                window.set_maximized(next_maximized);
                main_window
                    .global::<WindowInfo>()
                    .set_is_maximized(next_maximized);
            }
        }
    );
}

#[cfg(target_os = "macos")]
#[tracing::instrument(level = "debug", skip_all)]
fn activate_macos_app() {
    use std::ffi::{c_char, c_void};

    type ObjId = *mut c_void;
    type Sel = *mut c_void;

    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> ObjId;
        fn sel_registerName(name: *const c_char) -> Sel;
        fn objc_msgSend();
    }

    unsafe {
        let msg_id: unsafe extern "C" fn(ObjId, Sel) -> ObjId =
            std::mem::transmute(objc_msgSend as *const ());
        let msg_void_bool: unsafe extern "C" fn(ObjId, Sel, bool) =
            std::mem::transmute(objc_msgSend as *const ());
        let msg_void_id: unsafe extern "C" fn(ObjId, Sel, ObjId) =
            std::mem::transmute(objc_msgSend as *const ());
        let msg_bool: unsafe extern "C" fn(ObjId, Sel) -> bool =
            std::mem::transmute(objc_msgSend as *const ());
        let msg_usize: unsafe extern "C" fn(ObjId, Sel) -> usize =
            std::mem::transmute(objc_msgSend as *const ());
        let msg_id_usize: unsafe extern "C" fn(ObjId, Sel, usize) -> ObjId =
            std::mem::transmute(objc_msgSend as *const ());

        let ns_app_class = objc_getClass(b"NSApplication\0".as_ptr().cast::<c_char>());
        if ns_app_class.is_null() {
            return;
        }
        let shared_app_sel = sel_registerName(b"sharedApplication\0".as_ptr().cast::<c_char>());
        let app = msg_id(ns_app_class, shared_app_sel);
        if app.is_null() {
            return;
        }

        let activate_sel =
            sel_registerName(b"activateIgnoringOtherApps:\0".as_ptr().cast::<c_char>());
        msg_void_bool(app, activate_sel, true);

        let windows_sel = sel_registerName(b"windows\0".as_ptr().cast::<c_char>());
        let windows = msg_id(app, windows_sel);
        if windows.is_null() {
            return;
        }

        let count_sel = sel_registerName(b"count\0".as_ptr().cast::<c_char>());
        let obj_at_sel = sel_registerName(b"objectAtIndex:\0".as_ptr().cast::<c_char>());
        let can_main_sel = sel_registerName(b"canBecomeMainWindow\0".as_ptr().cast::<c_char>());
        let is_mini_sel = sel_registerName(b"isMiniaturized\0".as_ptr().cast::<c_char>());
        let demini_sel = sel_registerName(b"deminiaturize:\0".as_ptr().cast::<c_char>());
        let front_sel = sel_registerName(b"makeKeyAndOrderFront:\0".as_ptr().cast::<c_char>());

        let count = msg_usize(windows, count_sel);
        for index in 0..count {
            let win = msg_id_usize(windows, obj_at_sel, index);
            if win.is_null() {
                continue;
            }
            if !msg_bool(win, can_main_sel) {
                continue;
            }
            if msg_bool(win, is_mini_sel) {
                msg_void_id(win, demini_sel, std::ptr::null_mut());
            }
            msg_void_id(win, front_sel, std::ptr::null_mut());
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tracing::instrument(level = "debug", skip_all)]
fn setup_tray(main_window: &MainWindow, state_manager: &StateManager) -> Option<AppTray> {
    let tray = match AppTray::new() {
        Ok(t) => t,
        Err(e) => {
            tracing::error!("Failed to initialize system tray: {:?}", e);
            return None;
        }
    };

    let mw_weak = main_window.as_weak();
    tray.on_show_window(move || {
        tracing::debug!("Tray show_window activated");
        if let Some(mw) = mw_weak.upgrade() {
            mw.window().set_minimized(false);
            if let Err(err) = mw.show() {
                tracing::error!("Failed to show main window from tray: {:?}", err);
            }
            #[cfg(target_os = "macos")]
            activate_macos_app();
        }
    });

    tray.on_quit(move || {
        let _ = slint::quit_event_loop();
    });

    let mw_weak = main_window.as_weak();
    let state_manager = state_manager.clone();
    crate::slint_cb!(main_window.window(), on_close_requested, move || {
        let minimize_to_tray = state_manager
            .get_preference_config()
            .load(&MINIMIZE_TO_TRAY)
            .value::<bool>()
            .unwrap_or(false);

        if minimize_to_tray {
            if let Some(mw) = mw_weak.upgrade() {
                let _ = mw.hide();
            }
            slint::CloseRequestResponse::HideWindow
        } else {
            let _ = slint::quit_event_loop();
            slint::CloseRequestResponse::HideWindow
        }
    });

    Some(tray)
}

#[tracing::instrument(level = "debug", skip_all)]
fn handle_cover_fetch<F>(
    mw_weak: slint::Weak<MainWindow>,
    cache_dir: PathBuf,
    song_id: String,
    cover_url: String,
    update_cover: F,
) -> Image
where
    F: Fn(&MainWindow, Image) + Send + 'static,
{
    load_or_fetch_image(cover_url.as_str(), &cache_dir, move |image| {
        let Some(main_window) = mw_weak.upgrade() else {
            return;
        };
        let cover_helper = main_window.global::<CoverHelper>();
        cover_helper.set_cover_revision(cover_helper.get_cover_revision().wrapping_add(1));
        if !song_id.is_empty() {
            let player_props = main_window.global::<PlayerProps>();
            let current = player_props.get_current_song();
            if current.id == song_id {
                update_cover(&main_window, image);
            }
        }
    })
}

#[tracing::instrument(level = "debug", skip_all)]
fn setup_cover_helper(main_window: &MainWindow, state_manager: &StateManager) {
    let mw_high = main_window.as_weak();
    let cache_dir_high = state_manager.get_cache_dir();
    crate::slint_cb!(
        trace,
        main_window.global::<CoverHelper>(),
        on_fetch_cover_high,
        move |song_model| {
            trace!("Fetching high-res cover for song {}", song_model.title);
            let song_id = song_model.id.to_string();
            let cover_url = if !song_model.coverPathUrlHigh.is_empty() {
                song_model.coverPathUrlHigh.to_string()
            } else {
                song_model.coverPathUrlLow.to_string()
            };
            handle_cover_fetch(
                mw_high.clone(),
                cache_dir_high.clone(),
                song_id,
                cover_url,
                |main_window, image| {
                    let player_props = main_window.global::<PlayerProps>();
                    let mut current = player_props.get_current_song();
                    current.coverPathHigh = image;
                    player_props.set_current_song(current);
                },
            )
        }
    );

    let mw_low = main_window.as_weak();
    let cache_dir_low = state_manager.get_cache_dir();
    crate::slint_cb!(
        trace,
        main_window.global::<CoverHelper>(),
        on_fetch_cover_low,
        move |song_model| {
            trace!("Fetching low-res cover for song {}", song_model.title);
            let song_id = song_model.id.to_string();
            let cover_url = song_model.coverPathUrlLow.to_string();
            handle_cover_fetch(
                mw_low.clone(),
                cache_dir_low.clone(),
                song_id,
                cover_url,
                |main_window, image| {
                    let player_props = main_window.global::<PlayerProps>();
                    let mut current = player_props.get_current_song();
                    current.coverPathLow = image;
                    player_props.set_current_song(current);
                },
            )
        }
    );
}

#[tracing::instrument(level = "debug", skip_all)]
fn setup_song_list_helper(main_window: &MainWindow, state_manager: &StateManager) {
    let main_window_weak = main_window.as_weak();
    let cache_dir = state_manager.get_cache_dir();
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_filter_and_sort_songs,
        move |songs, query, criterion, ascending| {
            let Some(main_window) = main_window_weak.upgrade() else {
                return songs;
            };
            let theme = main_window.global::<Theme>();
            utils::filter_and_sort_songs(
                songs,
                &query,
                criterion,
                ascending,
                theme.get_songListItemHeight() as usize,
                theme.get_songListItemWidth() as usize,
                cache_dir.clone(),
            )
        }
    );

    crate::slint_cb!(
        main_window.global::<UtilCallbacks>(),
        on_update_selection,
        move |current, clicked, anchor, is_ctrl, is_shift, is_right, total| {
            let current_vec: Vec<i32> = (0..current.row_count())
                .filter_map(|i| current.row_data(i))
                .collect();
            let res = utils::update_selection(
                &current_vec,
                clicked,
                anchor,
                is_ctrl,
                is_shift,
                is_right,
                total as usize,
            );
            ModelRc::new(VecModel::from(res))
        }
    );

    crate::slint_cb!(
        trace,
        main_window.global::<UtilCallbacks>(),
        on_is_index_selected,
        move |selected, index| {
            (0..selected.row_count()).any(|i| selected.row_data(i) == Some(index))
        }
    );

    crate::slint_cb!(
        main_window.global::<UtilCallbacks>(),
        on_get_selected_songs,
        move |display_songs, selected_indices| {
            if selected_indices.row_count() == 0 {
                return ModelRc::default();
            }
            let songs: Vec<SongModel> = (0..selected_indices.row_count())
                .filter_map(|i| selected_indices.row_data(i))
                .filter(|&idx| idx >= 0)
                .filter_map(|idx| display_songs.row_data(idx as usize))
                .collect();
            ModelRc::new(VecModel::from(songs))
        }
    );

    crate::slint_cb!(
        main_window.global::<UtilCallbacks>(),
        on_select_all,
        move |total| {
            let res = utils::select_all(total as usize);
            ModelRc::new(VecModel::from(res))
        }
    );

    crate::slint_cb!(
        main_window.global::<UtilCallbacks>(),
        on_validate_input,
        move |value, rule| utils::validate_input(value.as_str(), rule.as_str())
    );

    crate::slint_cb!(
        trace,
        main_window.global::<UtilCallbacks>(),
        on_has_active_extension_providers,
        move |providers| {
            (0..providers.row_count())
                .filter_map(|i| providers.row_data(i))
                .any(|p| p.enabled)
        }
    );

    crate::slint_cb!(
        main_window.global::<UtilCallbacks>(),
        on_options_to_context_items,
        move |options| {
            let items: Vec<ContextMenuItem> = (0..options.row_count())
                .filter_map(|i| options.row_data(i))
                .map(|opt| ContextMenuItem {
                    action_id: if opt.id.is_empty() {
                        opt.label.clone()
                    } else {
                        opt.id.clone()
                    },
                    title: if opt.label.is_empty() {
                        opt.id
                    } else {
                        opt.label
                    },
                    ..Default::default()
                })
                .collect();
            ModelRc::new(VecModel::from(items))
        }
    );

    let state_manager_ext = state_manager.clone();
    let ext_icon_cache: Rc<RefCell<HashMap<String, Image>>> = Rc::new(RefCell::new(HashMap::new()));
    let cache_generation = Arc::new(AtomicU64::new(0));
    let last_generation = Cell::new(0_u64);
    let bump_icon_revision = |main_window_weak: slint::Weak<MainWindow>| {
        if let Err(error) = slint::invoke_from_event_loop(move || {
            if let Some(main_window) = main_window_weak.upgrade() {
                let util_callbacks = main_window.global::<UtilCallbacks>();
                let next_revision = util_callbacks.get_extension_icon_revision().wrapping_add(1);
                util_callbacks.set_extension_icon_revision(next_revision);
                main_window.window().request_redraw();
            }
        }) {
            tracing::error!(
                "Failed to bump extension icon revision on event loop: {:?}",
                error
            );
        }
    };
    let ext_handler = state_manager_ext.get_extension_handler();
    let cache_generation_updated = cache_generation.clone();
    let mw_updated = main_window.as_weak();
    let _ = ext_handler.on_extensions_updated.listen(move |_| {
        cache_generation_updated.fetch_add(1, Ordering::Relaxed);
        bump_icon_revision(mw_updated.clone());
    });
    let cache_generation_loaded = cache_generation.clone();
    let mw_loaded = main_window.as_weak();
    let _ = ext_handler.on_extension_icon_loaded.listen(move |_| {
        cache_generation_loaded.fetch_add(1, Ordering::Relaxed);
        bump_icon_revision(mw_loaded.clone());
    });
    crate::slint_cb!(
        trace,
        main_window.global::<UtilCallbacks>(),
        on_resolve_extension_icon,
        move |pkg| {
            let pkg_str = pkg.as_str();
            if pkg_str.is_empty() {
                return Image::default();
            }
            let current_generation = cache_generation.load(Ordering::Relaxed);
            if last_generation.get() != current_generation {
                ext_icon_cache.borrow_mut().clear();
                last_generation.set(current_generation);
            }
            if let Some(cached) = ext_icon_cache.borrow().get(pkg_str) {
                return cached.clone();
            }
            let img = state_manager_ext
                .get_extension_handler()
                .resolve_extension_icon(pkg_str)
                .map(load_image)
                .unwrap_or_default();
            if img.size().width > 0 {
                ext_icon_cache
                    .borrow_mut()
                    .insert(pkg_str.to_string(), img.clone());
            }
            img
        }
    );
    crate::slint_cb!(
        trace,
        main_window.global::<UtilCallbacks>(),
        on_playlist_badge,
        move |playlist_id| {
            if recommendations::is_taste_mix_playlist_id(Some(playlist_id.as_str())) {
                "Taste Mix".into()
            } else {
                slint::SharedString::default()
            }
        }
    );
}

#[derive(Default)]
struct SmartPlaylistPickerState {
    all_songs: Vec<(String, String, String)>,
    local_db_ids: HashSet<String>,
    selected_ids: HashSet<String>,
    selected_labels: HashMap<String, String>,
    filter: String,
}

#[tracing::instrument(level = "debug", skip_all)]
fn format_seed_song_entry(song: &Song) -> Option<(String, String, String)> {
    let inner = song.song.as_ref()?;
    let id = inner
        .id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())?
        .to_string();
    let title = inner
        .title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())?
        .to_string();
    let artists = song
        .artists
        .iter()
        .filter_map(|artist| artist.artist_name.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    Some((id, title, artists))
}

#[tracing::instrument(level = "debug", skip_all)]
fn format_seed_song_label(title: &str, artists: &str) -> String {
    if artists.is_empty() {
        title.to_string()
    } else {
        format!("{title} - {artists}")
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn sync_smart_playlist_picker_ui(window: &MainWindow, picker: &SmartPlaylistPickerState) {
    let query = picker.filter.trim().to_ascii_lowercase();
    let items: Vec<SmartPlaylistSeedItem> = picker
        .all_songs
        .iter()
        .filter(|(_, title, artists)| {
            if query.is_empty() {
                return true;
            }
            title.to_ascii_lowercase().contains(&query)
                || artists.to_ascii_lowercase().contains(&query)
        })
        .map(|(id, title, artists)| SmartPlaylistSeedItem {
            id: id.clone().into(),
            title: title.clone().into(),
            artists: artists.clone().into(),
            selected: picker.selected_ids.contains(id),
        })
        .collect();
    let state = window.global::<SmartPlaylistState>();
    state.set_library_songs(ModelRc::new(VecModel::from(items)));
    state.set_selected_count(picker.selected_ids.len() as i32);
    state.set_is_loading_songs(false);
}

#[tracing::instrument(level = "debug", skip_all)]
fn open_smart_playlist_picker(
    weak: slint::Weak<MainWindow>,
    sm: StateManager,
    picker_open: Arc<Mutex<SmartPlaylistPickerState>>,
    preselected_songs: Vec<Song>,
) {
    let mut preselected_entries: Vec<(String, String, String)> = Vec::new();
    let mut preselected_ids = HashSet::new();
    let mut preselected_labels = HashMap::new();
    for song in &preselected_songs {
        if let Some((id, title, artists)) = format_seed_song_entry(song) {
            if preselected_ids.insert(id.clone()) {
                preselected_labels.insert(id.clone(), format_seed_song_label(&title, &artists));
                preselected_entries.push((id, title, artists));
            }
        }
    }
    let selected_count = preselected_ids.len() as i32;
    {
        let mut picker = picker_open.lock().unwrap();
        picker.all_songs = preselected_entries.clone();
        picker.local_db_ids.clear();
        picker.selected_ids = preselected_ids.clone();
        picker.selected_labels = preselected_labels;
        picker.filter.clear();
    }
    if let Some(window) = weak.upgrade() {
        let state = window.global::<SmartPlaylistState>();
        state.set_error_message("".into());
        state.set_generation_status("".into());
        state.set_song_filter("".into());
        state.set_selected_count(selected_count);
        state.set_library_songs(ModelRc::default());
        state.set_is_loading_songs(true);
        state.set_show_modal(true);
    }
    tokio::spawn(
        async move {
            let db = sm.get_database();
            let fetched = db
                .get_songs_by_options(GetSongOptions::default())
                .await
                .unwrap_or_default();
            let mut seen_ids = HashSet::new();
            let mut local_db_ids = HashSet::new();
            let mut entries: Vec<(String, String, String)> = Vec::new();
            for entry in preselected_entries {
                if seen_ids.insert(entry.0.clone()) {
                    entries.push(entry);
                }
            }
            for song in fetched {
                let Some((id, title, artists)) = format_seed_song_entry(&song) else {
                    continue;
                };
                local_db_ids.insert(id.clone());
                if !seen_ids.insert(id.clone()) {
                    continue;
                }
                entries.push((id, title, artists));
            }
            entries.sort_by(|a, b| {
                let a_sel = preselected_ids.contains(&a.0);
                let b_sel = preselected_ids.contains(&b.0);
                b_sel
                    .cmp(&a_sel)
                    .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
                    .then_with(|| a.2.to_ascii_lowercase().cmp(&b.2.to_ascii_lowercase()))
            });
            let _ = weak.upgrade_in_event_loop(move |window| {
                let mut picker = picker_open.lock().unwrap();
                picker.all_songs = entries;
                picker.local_db_ids = local_db_ids;
                sync_smart_playlist_picker_ui(&window, &picker);
            });
        }
        .in_current_span(),
    );
}

#[tracing::instrument(level = "debug", skip_all)]
fn setup_song_cbs(
    main_window: &MainWindow,
    state_manager: &StateManager,
    lifecycle: Rc<RefCell<PageLifecycleManager>>,
) {
    let picker_state = Arc::new(Mutex::new(SmartPlaylistPickerState::default()));
    let sm = state_manager.clone();
    let main_window_weak_play = main_window.as_weak();
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_play_song,
        move |song_model| {
            let song = Song::from(song_model);
            let origin = main_window_weak_play
                .upgrade()
                .map(|window| {
                    playback_source_for_page(window.global::<AppProps>().get_active_page())
                })
                .unwrap_or(PlaybackSource::Manual);
            let sm = sm.clone();
            tokio::spawn(
                async move {
                    let queue = sm.get_player_handler();
                    queue.play_now_with_origin(vec![song], origin).await;
                }
                .in_current_span(),
            );
        }
    );

    let sm = state_manager.clone();
    let main_window_weak = main_window.as_weak();
    let picker_open = Arc::clone(&picker_state);
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_open_smart_playlist_modal,
        move || {
            open_smart_playlist_picker(
                main_window_weak.clone(),
                sm.clone(),
                Arc::clone(&picker_open),
                Vec::new(),
            );
        }
    );

    let sm = state_manager.clone();
    let main_window_weak = main_window.as_weak();
    let picker_open_songs = Arc::clone(&picker_state);
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_open_smart_playlist_modal_with_songs,
        move |song_models| {
            let songs: Vec<Song> = crate::utils::IntoVec::into_vec(song_models)
                .into_iter()
                .map(Song::from)
                .collect();
            open_smart_playlist_picker(
                main_window_weak.clone(),
                sm.clone(),
                Arc::clone(&picker_open_songs),
                songs,
            );
        }
    );

    let main_window_weak = main_window.as_weak();
    let picker_filter = Arc::clone(&picker_state);
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_filter_smart_playlist_songs,
        move |query| {
            let mut picker = picker_filter.lock().unwrap();
            picker.filter = query.to_string();
            if let Some(window) = main_window_weak.upgrade() {
                sync_smart_playlist_picker_ui(&window, &picker);
            }
        }
    );

    let main_window_weak = main_window.as_weak();
    let picker_toggle = Arc::clone(&picker_state);
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_toggle_smart_playlist_seed_song,
        move |song_id| {
            let id = song_id.to_string();
            let mut picker = picker_toggle.lock().unwrap();
            if !picker.selected_ids.remove(&id) {
                picker.selected_ids.insert(id.clone());
                if let Some((_, title, artists)) =
                    picker.all_songs.iter().find(|entry| entry.0 == id)
                {
                    let label = format_seed_song_label(title, artists);
                    picker.selected_labels.insert(id, label);
                }
            } else {
                picker.selected_labels.remove(&id);
            }
            if let Some(window) = main_window_weak.upgrade() {
                sync_smart_playlist_picker_ui(&window, &picker);
            }
        }
    );

    let sm = state_manager.clone();
    let main_window_weak = main_window.as_weak();
    let picker_submit = Arc::clone(&picker_state);
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_create_smart_playlist,
        move |name, mood, languages, genres, seed_songs| {
            let (seed_song_ids, fallback_seed_labels): (Vec<String>, Vec<String>) = {
                let picker = picker_submit.lock().unwrap();
                let ids: Vec<String> = picker.selected_ids.iter().cloned().collect();
                let fallbacks: Vec<String> = picker
                    .selected_ids
                    .iter()
                    .filter(|id| !picker.local_db_ids.contains(*id))
                    .filter_map(|id| picker.selected_labels.get(id).cloned())
                    .collect();
                (ids, fallbacks)
            };
            let status_text = if !seed_song_ids.is_empty() {
                "Analyzing your taste profile & selected tracks..."
            } else {
                "Curating personalized tracks with Taste Explorer..."
            };
            if let Some(window) = main_window_weak.upgrade() {
                let state = window.global::<SmartPlaylistState>();
                state.set_is_generating(true);
                state.set_generation_status(status_text.into());
                state.set_error_message("".into());
            }
            let name_str = name.to_string();
            let mood_str = mood.to_string();
            let languages_str = languages.to_string();
            let genres_str = genres.to_string();
            let mut seed_songs_str = seed_songs.to_string();
            if !fallback_seed_labels.is_empty() {
                let extra = fallback_seed_labels.join(", ");
                if seed_songs_str.trim().is_empty() {
                    seed_songs_str = extra;
                } else {
                    seed_songs_str = format!("{}, {extra}", seed_songs_str.trim());
                }
            }
            let sm = sm.clone();
            let weak = main_window_weak.clone();
            tokio::spawn(
                async move {
                    let input = recommendations::SmartPlaylistInput {
                        name: name_str,
                        mood: mood_str,
                        languages: languages_str,
                        genres: genres_str,
                        seed_songs: seed_songs_str,
                        seed_song_ids,
                    };
                    match sm
                        .get_recommendation_service()
                        .create_smart_playlist(
                            &sm.get_database(),
                            &sm.get_preference_config(),
                            input,
                        )
                        .await
                    {
                        Ok(created) => {
                            let _ = weak.upgrade_in_event_loop(move |window| {
                                let state = window.global::<SmartPlaylistState>();
                                state.set_is_generating(false);
                                state.set_generation_status("".into());
                                state.set_show_modal(false);
                                state.set_error_message("".into());
                            });
                            main_content::playlists::PlaylistsPageHandler::invalidate_cache_for(
                                &sm.get_cache_dir(),
                            );
                            main_content::playlists::PlaylistsPageHandler::refresh_playlists(
                                weak.clone(),
                                sm.clone(),
                            )
                            .await;
                            show_toast(
                                &weak,
                                format!(
                                    "Created '{}' ({} tracks)!",
                                    created.playlist_name, created.track_count
                                ),
                            );
                        }
                        Err(error) => {
                            tracing::error!("Failed to create smart playlist: {:?}", error);
                            let error_text = format!("Could not create playlist: {error}");
                            let _ = weak.upgrade_in_event_loop(move |window| {
                                let state = window.global::<SmartPlaylistState>();
                                state.set_is_generating(false);
                                state.set_generation_status("".into());
                                state.set_error_message(error_text.into());
                            });
                        }
                    }
                }
                .in_current_span(),
            );
        }
    );

    let sm = state_manager.clone();
    let main_window_weak = main_window.as_weak();
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_cache_playlist_songs,
        move |song_models| {
            let songs: Vec<Song> = (0..song_models.row_count())
                .filter_map(|i| song_models.row_data(i))
                .map(Song::from)
                .collect();
            let sm = sm.clone();
            let weak = main_window_weak.clone();
            tokio::spawn(
                async move {
                    let cached = playlist_cache::cache_playlist(&sm, &songs, |message| {
                        show_toast(&weak, message);
                    })
                    .await;
                    if let Err(error) = cached {
                        tracing::error!("Failed to cache playlist: {:?}", error);
                        show_toast(&weak, error.to_string());
                    }
                }
                .in_current_span(),
            );
        }
    );

    let sm = state_manager.clone();
    let main_window_weak = main_window.as_weak();
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_save_playlist_locally,
        move |playlist_model, song_models| {
            let playlist = Playlist::from(playlist_model);
            let songs: Vec<Song> = (0..song_models.row_count())
                .filter_map(|i| song_models.row_data(i))
                .map(Song::from)
                .collect();
            let sm = sm.clone();
            let weak = main_window_weak.clone();
            tokio::spawn(
                async move {
                    main_content::playlists::PlaylistsPageHandler::save_playlist_to_local_library(
                        weak,
                        sm,
                        playlist,
                        Some(songs),
                    )
                    .await;
                }
                .in_current_span(),
            );
        }
    );

    let sm = state_manager.clone();
    let main_window_weak = main_window.as_weak();
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_add_song_to_queue,
        move |song_model| {
            let song = Song::from(song_model);
            let message = format_queue_toast_message(std::slice::from_ref(&song), "Added");
            let origin = main_window_weak
                .upgrade()
                .map(|window| {
                    playback_source_for_page(window.global::<AppProps>().get_active_page())
                })
                .unwrap_or(PlaybackSource::Manual);
            let sm = sm.clone();
            let weak = main_window_weak.clone();
            tokio::spawn(
                async move {
                    let queue = sm.get_player_handler();
                    queue.add_to_queue_with_origin(vec![song], origin).await;
                    show_toast(&weak, message);
                }
                .in_current_span(),
            );
        }
    );

    let sm = state_manager.clone();
    let main_window_weak = main_window.as_weak();
    let lifecycle_song_detail = lifecycle;
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_song_detail_action,
        move |action, song_models| {
            let songs = (0..song_models.row_count())
                .filter_map(|i| song_models.row_data(i))
                .map(Song::from)
                .collect::<Vec<_>>();
            let mut origin = PlaybackSource::Manual;
            if let Some(window) = main_window_weak.upgrade() {
                let active_page = window.global::<AppProps>().get_active_page();
                origin = playback_source_for_page(active_page);
                if lifecycle_song_detail.borrow().handle_song_detail_action(
                    active_page,
                    action,
                    &songs,
                ) {
                    return;
                }
            }
            let message = if action == SongDetailAction::AddToQueue && !songs.is_empty() {
                Some(format_queue_toast_message(&songs, "Added"))
            } else {
                None
            };
            let sm = sm.clone();
            let weak = main_window_weak.clone();
            tokio::spawn(
                async move {
                    let queue = sm.get_player_handler();
                    match action {
                        SongDetailAction::Play => {
                            queue.play_now_with_origin(songs, origin).await;
                        }
                        SongDetailAction::AddToQueue => {
                            queue.add_to_queue_with_origin(songs, origin).await;
                            if let Some(toast_message) = message {
                                show_toast(&weak, toast_message);
                            }
                        }
                    }
                }
                .in_current_span(),
            );
        }
    );

    let main_window_weak = main_window.as_weak();
    let sm = state_manager.clone();
    crate::slint_cb!(
        main_window.global::<BottomBarCallbacks>(),
        on_play_pause_clicked,
        move || {
            let Some(main_window) = main_window_weak.upgrade() else {
                return;
            };
            let currently_playing = main_window.global::<PlayerProps>().get_playing();
            let sm = sm.clone();
            tokio::spawn(
                async move {
                    let player_handler = sm.get_player_handler();
                    if currently_playing {
                        let _ = player_handler.pause().await;
                    } else {
                        let _ = player_handler.play().await;
                    }
                }
                .in_current_span(),
            );
        }
    );

    let sm = state_manager.clone();
    crate::slint_cb!(
        main_window.global::<BottomBarCallbacks>(),
        on_toggle_repeat,
        move || {
            let sm = sm.clone();
            tokio::spawn(
                async move {
                    let player_handler = sm.get_player_handler();
                    let next_mode = match player_handler.player_data.get_repeat_mode() {
                        RepeatMode::RepeatNone => RepeatMode::RepeatOnce,
                        RepeatMode::RepeatOnce => RepeatMode::RepeatInfinite,
                        RepeatMode::RepeatInfinite => RepeatMode::RepeatNone,
                    };
                    player_handler.player_data.set_repeat_mode(next_mode);
                }
                .in_current_span(),
            );
        }
    );
}

#[tracing::instrument(level = "debug", skip_all)]
fn resolve_current_song_covers(
    main_window: &MainWindow,
    state_manager: &StateManager,
    song_model: SongModel,
) {
    let song_id = song_model.id.clone();
    if song_id.is_empty() {
        return;
    }
    let mw_weak = main_window.as_weak();
    let cache_dir = state_manager.get_cache_dir();
    let low_url = song_model.coverPathUrlLow.clone();
    let high_url = song_model.coverPathUrlHigh.clone();

    tokio::spawn(
        async move {
            let low_img = resolve_image(low_url.as_str(), &cache_dir).await;
            let high_img = resolve_image(high_url.as_str(), &cache_dir).await;
            if low_img.is_none() && high_img.is_none() {
                return;
            }

            let _ = slint::invoke_from_event_loop(move || {
                let low_img = low_img.as_ref().map(load_image).unwrap_or_default();
                let high_img = high_img.as_ref().map(load_image).unwrap_or_default();

                let Some(main_window) = mw_weak.upgrade() else {
                    return;
                };
                let player_props = main_window.global::<PlayerProps>();
                let mut current = player_props.get_current_song();
                if current.id != song_id {
                    return;
                }

                current.coverPathLow = low_img;
                current.coverPathHigh = high_img;

                player_props.set_current_song(current);
            });
        }
        .in_current_span(),
    );
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn update_player_event_props(player_props: &PlayerProps, event: &PlayerEvent) {
    match event {
        PlayerEvent::Loading(_) => {
            player_props.set_loading(true);
        }
        PlayerEvent::Play(_) => {
            player_props.set_playing(true);
            player_props.set_loading(false);
        }
        PlayerEvent::Pause(_) => {
            player_props.set_playing(false);
            player_props.set_loading(false);
        }
        PlayerEvent::Ended(_) | PlayerEvent::Error(_) => {
            player_props.set_loading(false);
        }
        PlayerEvent::TimeUpdate(pos) => {
            let ms = (pos.seconds * 1000 + (pos.nanos / 1_000_000) as i64) as i32;
            player_props.set_current_duration_ms(ms);
            player_props.set_current_pos_str(format_duration(pos.seconds).into());
        }
    }
}

const FAVORITES_PLAYLIST_ID: &str = "favorites";
const FAVORITES_PLAYLIST_NAME: &str = "Favorites";

#[tracing::instrument(level = "debug", skip_all)]
async fn sync_favorite_state(
    main_window_weak: slint::Weak<MainWindow>,
    state_manager: StateManager,
    song_id: Option<String>,
) {
    let is_favorite = match song_id {
        Some(id) => match state_manager
            .get_database()
            .is_song_in_playlist(FAVORITES_PLAYLIST_ID, &id)
            .await
        {
            Ok(found) => found,
            Err(err) => {
                tracing::error!(
                    "Failed to check favorite state for song '{}': {:?}",
                    id,
                    err
                );
                false
            }
        },
        None => false,
    };

    let _ = slint::invoke_from_event_loop(move || {
        if let Some(main_window) = main_window_weak.upgrade() {
            main_window
                .global::<PlayerProps>()
                .set_is_favorite(is_favorite);
        }
    });
}

#[tracing::instrument(level = "debug", skip_all)]
async fn ensure_favorites_playlist(database: &database::Database) {
    let existing = database
        .get_playlists(
            Playlist {
                playlist_id: Some(FAVORITES_PLAYLIST_ID.to_string()),
                ..Default::default()
            },
            false,
        )
        .await;
    match existing {
        Ok(list) if !list.is_empty() => {}
        Ok(_) => {
            if let Err(err) = database
                .create_playlist(Playlist {
                    playlist_id: Some(FAVORITES_PLAYLIST_ID.to_string()),
                    playlist_name: FAVORITES_PLAYLIST_NAME.to_string(),
                    library_item: Some(true),
                    ..Default::default()
                })
                .await
            {
                tracing::error!("Failed to create Favorites playlist: {:?}", err);
            }
        }
        Err(err) => {
            tracing::error!("Failed to query Favorites playlist: {:?}", err);
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn toggle_current_song_favorite(
    main_window_weak: slint::Weak<MainWindow>,
    state_manager: StateManager,
) {
    let Some(song) = state_manager
        .get_player_handler()
        .player_data
        .current_song()
    else {
        return;
    };
    let Some(song_id) = song.get_id().map(|id| id.into_owned()) else {
        return;
    };
    let database = state_manager.get_database();
    let currently_favorite = match database
        .is_song_in_playlist(FAVORITES_PLAYLIST_ID, &song_id)
        .await
    {
        Ok(found) => found,
        Err(err) => {
            tracing::error!(
                "Failed to check favorite state for song '{}': {:?}",
                song_id,
                err
            );
            false
        }
    };

    let next_state = if currently_favorite {
        match database
            .remove_from_playlist(FAVORITES_PLAYLIST_ID, &[song_id.clone()])
            .await
        {
            Ok(()) => false,
            Err(err) => {
                tracing::error!(
                    "Failed to remove song '{}' from Favorites: {:?}",
                    song_id,
                    err
                );
                true
            }
        }
    } else {
        ensure_favorites_playlist(&database).await;
        match database
            .add_to_playlist(FAVORITES_PLAYLIST_ID, &[song])
            .await
        {
            Ok(added_songs) => {
                record_playlist_adds(&database, &added_songs).await;
                true
            }
            Err(err) => {
                tracing::error!("Failed to add song '{}' to Favorites: {:?}", song_id, err);
                false
            }
        }
    };

    let _ = slint::invoke_from_event_loop(move || {
        if let Some(main_window) = main_window_weak.upgrade() {
            main_window
                .global::<PlayerProps>()
                .set_is_favorite(next_state);
        }
    });
}

#[tracing::instrument(level = "debug", skip_all)]
fn apply_current_song(
    main_window_weak: slint::Weak<MainWindow>,
    state_manager: StateManager,
    song: Option<Song>,
) {
    let song_id = song
        .as_ref()
        .and_then(|current| current.get_id().map(|id| id.into_owned()));
    let active_idx = if song.is_some() {
        state_manager
            .get_player_handler()
            .player_data
            .get_current_idx() as i32
    } else {
        -1
    };
    tokio::spawn(
        sync_favorite_state(main_window_weak.clone(), state_manager.clone(), song_id)
            .in_current_span(),
    );
    let _ = slint::invoke_from_event_loop(move || {
        let Some(main_window) = main_window_weak.upgrade() else {
            return;
        };
        let song_model = song
            .map(SongModel::from)
            .unwrap_or_else(|| SongModel::from(Song::default()));
        main_window
            .global::<PlayerProps>()
            .set_current_song(song_model.clone());
        main_window
            .global::<QueuePageProps>()
            .set_active_idx(active_idx);
        resolve_current_song_covers(&main_window, &state_manager, song_model);
    });
}

#[tracing::instrument(level = "debug", skip_all)]
fn apply_player_event(main_window_weak: slint::Weak<MainWindow>, event: PlayerEventMessage) {
    let _ = slint::invoke_from_event_loop(move || {
        let Some(main_window) = main_window_weak.upgrade() else {
            return;
        };
        if let Some(ev) = &event.event {
            let player_props = main_window.global::<PlayerProps>();
            update_player_event_props(&player_props, ev);
        }
    });
}

#[tracing::instrument(level = "debug", skip_all)]
fn setup_player_listener(main_window: &MainWindow, state_manager: &StateManager) {
    let main_window_weak = main_window.as_weak();
    let state_manager = state_manager.clone();
    tokio::spawn(
        async move {
            let player_handler = state_manager.get_player_handler();

            let repeat_mode = player_handler.player_data.get_repeat_mode();
            let current_song = player_handler.player_data.current_song();
            let player_state = player_handler.get_player_state().await;
            let is_playing =
                player_state == extensions_proto::moosync::types::PlayerState::Playing as i32;
            let current_pos = player_handler.get_current_pos().unwrap_or_default();
            let queue = player_handler.player_data.get_queue();
            let autoplay_queue = player_handler.autoplay.get_queue();

            let mw_weak_init = main_window_weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(main_window) = mw_weak_init.upgrade() {
                    let player_props = main_window.global::<PlayerProps>();
                    player_props.set_repeat_mode(repeat_mode as i32);
                    player_props.set_playing(is_playing);
                    player_props.set_current_duration_ms(current_pos.as_millis() as i32);
                    player_props
                        .set_current_pos_str(format_duration(current_pos.as_secs() as i64).into());

                    let queue_props = main_window.global::<QueuePageProps>();
                    let queue_models: Vec<SongModel> =
                        queue.into_iter().map(SongModel::from).collect();
                    queue_props.set_queue(ModelRc::new(VecModel::from(queue_models)));
                    let autoplay_models: Vec<SongModel> =
                        autoplay_queue.into_iter().map(SongModel::from).collect();
                    queue_props.set_autoplay_queue(ModelRc::new(VecModel::from(autoplay_models)));
                }
            });
            apply_current_song(
                main_window_weak.clone(),
                state_manager.clone(),
                current_song,
            );

            let mw_weak_song = main_window_weak.clone();
            let sm_song = state_manager.clone();
            player_handler
                .player_data
                .on_song_changed
                .listen(move |song| {
                    apply_current_song(mw_weak_song.clone(), sm_song.clone(), song);
                });

            let main_window_weak_meta = main_window_weak.clone();
            let state_manager_meta = state_manager.clone();
            player_handler
                .player_data
                .on_song_metadata_updated
                .listen(move |song| {
                    apply_current_song(
                        main_window_weak_meta.clone(),
                        state_manager_meta.clone(),
                        Some(song),
                    );
                });

            let mw_weak_repeat = main_window_weak.clone();
            player_handler
                .player_data
                .on_repeat_changed
                .listen(move |mode| {
                    let mw_weak = mw_weak_repeat.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(main_window) = mw_weak.upgrade() {
                            main_window
                                .global::<PlayerProps>()
                                .set_repeat_mode(mode as i32);
                        }
                    });
                });

            let mw_weak_event = main_window_weak.clone();
            player_handler
                .player_data
                .on_player_event
                .listen(move |event| {
                    apply_player_event(mw_weak_event.clone(), event);
                });
        }
        .in_current_span(),
    );
}

#[tracing::instrument(level = "debug", skip_all)]
fn setup_player_bottom_bar_callbacks(main_window: &MainWindow, state_manager: &StateManager) {
    let sm = state_manager.clone();
    crate::slint_cb!(
        main_window.global::<BottomBarCallbacks>(),
        on_next_song,
        move || {
            let sm = sm.clone();
            tokio::spawn(
                async move {
                    let player_handler = sm.get_player_handler();
                    player_handler.next().await;
                }
                .in_current_span(),
            );
        }
    );

    let sm = state_manager.clone();
    crate::slint_cb!(
        main_window.global::<BottomBarCallbacks>(),
        on_prev_song,
        move || {
            let sm = sm.clone();
            tokio::spawn(
                async move {
                    let player_handler = sm.get_player_handler();
                    player_handler.prev().await;
                }
                .in_current_span(),
            );
        }
    );

    let sm = state_manager.clone();
    crate::slint_cb!(
        main_window.global::<BottomBarCallbacks>(),
        on_set_volume,
        move |volume| {
            let sm = sm.clone();
            tokio::spawn(
                async move {
                    let player_handler = sm.get_player_handler();
                    player_handler.set_volume(volume as u8).await;
                }
                .in_current_span(),
            );
        }
    );

    let sm = state_manager.clone();
    let mw_weak = main_window.as_weak();
    crate::slint_cb!(
        main_window.global::<BottomBarCallbacks>(),
        on_toggle_favorite,
        move || {
            let sm = sm.clone();
            let mw_weak = mw_weak.clone();
            tokio::spawn(toggle_current_song_favorite(mw_weak, sm).in_current_span());
        }
    );

    let sm = state_manager.clone();
    crate::slint_cb!(
        main_window.global::<BottomBarCallbacks>(),
        on_skip_song,
        move || {
            let sm = sm.clone();
            tokio::spawn(
                async move {
                    let player_handler = sm.get_player_handler();
                    player_handler.skip_song().await;
                }
                .in_current_span(),
            );
        }
    );

    let sm = state_manager.clone();
    crate::slint_cb!(
        main_window.global::<BottomBarCallbacks>(),
        on_shuffle,
        move || {
            let sm = sm.clone();
            tokio::spawn(
                async move {
                    let player_handler = sm.get_player_handler();
                    player_handler.player_data.shuffle();
                }
                .in_current_span(),
            );
        }
    );

    let seek_debounce = DebounceHandle::new();
    let sm = state_manager.clone();
    crate::slint_cb!(
        main_window.global::<BottomBarCallbacks>(),
        on_seek,
        move |pos_ms| {
            let safe_ms = pos_ms.max(0) as u64;
            let target_duration = Duration::from_millis(safe_ms);
            let player_handler = sm.get_player_handler();

            seek_debounce.debounce(
                Duration::from_millis(150),
                async move {
                    player_handler.seek(target_duration).await;
                }
                .in_current_span(),
            );
        }
    );
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn apply_updated_song_to_ui(
    main_window: &MainWindow,
    state_manager: &StateManager,
    song_model: SongModel,
) {
    update_lazy_model_item(
        &main_window.global::<AllSongsPageProps>().get_songs(),
        song_model.clone(),
    );
    update_lazy_model_item(
        &main_window.global::<AlbumContentPageProps>().get_songs(),
        song_model.clone(),
    );
    update_lazy_model_item(
        &main_window.global::<ArtistContentPageProps>().get_songs(),
        song_model.clone(),
    );
    update_lazy_model_item(
        &main_window.global::<PlaylistContentPageProps>().get_songs(),
        song_model.clone(),
    );
    update_lazy_model_item(
        &main_window.global::<GenreContentPageProps>().get_songs(),
        song_model.clone(),
    );
    update_lazy_model_item(
        &main_window.global::<QueuePageProps>().get_queue(),
        song_model.clone(),
    );
    for result in main_window
        .global::<SearchPageProps>()
        .get_provider_results()
        .iter()
    {
        update_lazy_model_item(&result.songs, song_model.clone());
    }

    let current = main_window.global::<PlayerProps>().get_current_song();
    if !song_model.id.is_empty() && current.id == song_model.id {
        main_window
            .global::<PlayerProps>()
            .set_current_song(song_model.clone());
        resolve_current_song_covers(main_window, state_manager, song_model);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn setup_entity_update_listeners(main_window: &MainWindow, state_manager: &StateManager) {
    let database = state_manager.get_database();

    let mw_song = main_window.as_weak();
    let sm_song = state_manager.clone();
    database.on_song_updated.listen(move |updated_song| {
        sm_song
            .get_player_handler()
            .player_data
            .update_song_in_queue(&updated_song);
        let mw_weak = mw_song.clone();
        let sm_ui = sm_song.clone();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(main_window) = mw_weak.upgrade() else {
                return;
            };
            let song_model = SongModel::from(updated_song);
            apply_updated_song_to_ui(&main_window, &sm_ui, song_model);
        });
    });

    let mw_album = main_window.as_weak();
    let sm_album = state_manager.clone();
    database.on_album_updated.listen(move |updated_album| {
        let mw_weak = mw_album.clone();
        let sm_ui = sm_album.clone();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(main_window) = mw_weak.upgrade() else {
                return;
            };
            let mut album_model = AlbumModel::from(updated_album);
            update_lazy_model_item(
                &main_window.global::<AlbumsPageProps>().get_albums(),
                album_model.clone(),
            );
            for result in main_window
                .global::<SearchPageProps>()
                .get_provider_results()
                .iter()
            {
                update_lazy_model_item(&result.albums, album_model.clone());
            }
            if !album_model.id.is_empty()
                && main_window
                    .global::<AlbumsPageProps>()
                    .get_selected_album()
                    .id
                    == album_model.id
            {
                album_model.coverPath = find_cached_or_local_image(
                    album_model.coverPathUrl.as_str(),
                    &sm_ui.get_cache_dir(),
                )
                .unwrap_or_default();
                main_window
                    .global::<AlbumsPageProps>()
                    .set_selected_album(album_model);
            }
        });
    });

    let mw_artist = main_window.as_weak();
    let sm_artist = state_manager.clone();
    database.on_artist_updated.listen(move |updated_artist| {
        let mw_weak = mw_artist.clone();
        let sm_ui = sm_artist.clone();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(main_window) = mw_weak.upgrade() else {
                return;
            };
            let mut artist_model = ArtistModel::from(updated_artist);
            update_lazy_model_item(
                &main_window.global::<ArtistsPageProps>().get_artists(),
                artist_model.clone(),
            );
            for result in main_window
                .global::<SearchPageProps>()
                .get_provider_results()
                .iter()
            {
                update_lazy_model_item(&result.artists, artist_model.clone());
            }
            if !artist_model.id.is_empty()
                && main_window
                    .global::<ArtistsPageProps>()
                    .get_selected_artist()
                    .id
                    == artist_model.id
            {
                artist_model.coverPath = find_cached_or_local_image(
                    artist_model.coverPathUrl.as_str(),
                    &sm_ui.get_cache_dir(),
                )
                .unwrap_or_default();
                main_window
                    .global::<ArtistsPageProps>()
                    .set_selected_artist(artist_model);
            }
        });
    });

    let mw_playlist = main_window.as_weak();
    let sm_playlist = state_manager.clone();
    database
        .on_playlist_updated
        .listen(move |updated_playlist| {
            let mw_weak = mw_playlist.clone();
            let sm_ui = sm_playlist.clone();
            let _ = slint::invoke_from_event_loop(move || {
                let Some(main_window) = mw_weak.upgrade() else {
                    return;
                };
                let mut playlist_model = PlaylistModel::from(updated_playlist);
                update_lazy_model_item(
                    &main_window.global::<PlaylistsPageProps>().get_playlists(),
                    playlist_model.clone(),
                );
                for result in main_window
                    .global::<SearchPageProps>()
                    .get_provider_results()
                    .iter()
                {
                    update_lazy_model_item(&result.playlists, playlist_model.clone());
                }
                if !playlist_model.id.is_empty()
                    && main_window
                        .global::<PlaylistsPageProps>()
                        .get_selected_playlist()
                        .id
                        == playlist_model.id
                {
                    playlist_model.coverPath = find_cached_or_local_image(
                        playlist_model.coverPathUrl.as_str(),
                        &sm_ui.get_cache_dir(),
                    )
                    .unwrap_or_default();
                    main_window
                        .global::<PlaylistsPageProps>()
                        .set_selected_playlist(playlist_model);
                }
            });
        });
}

#[tracing::instrument(level = "debug", skip_all)]
fn setup_player_events(main_window: &MainWindow, state_manager: &StateManager) {
    // Clear default values on load
    main_window
        .global::<PlayerProps>()
        .set_current_song(SongModel::from(Song::default()));
    main_window
        .global::<QueuePageProps>()
        .set_queue(ModelRc::new(VecModel::default()));

    setup_player_listener(main_window, state_manager);
    setup_player_bottom_bar_callbacks(main_window, state_manager);
    setup_entity_update_listeners(main_window, state_manager);
}

#[tracing::instrument(level = "debug", skip_all)]
fn setup_ui(main_window: &MainWindow, state_manager: &StateManager) {
    setup_resize(main_window);
    setup_window_controls(main_window);
    setup_cover_helper(main_window, state_manager);
    setup_song_list_helper(main_window, state_manager);

    let main_pages = PageLifecycleManager::get_main_pages(main_window, state_manager);
    let settings_pages = PageLifecycleManager::get_settings_pages(main_window, state_manager);
    let queue_page = PageLifecycleManager::get_queue_page(main_window, state_manager);

    let initial_main_page = main_window.global::<AppProps>().get_active_page();
    let initial_settings_page = SettingsPages::Extensions;

    let lifecycle = std::rc::Rc::new(std::cell::RefCell::new(PageLifecycleManager::new(
        main_pages,
        settings_pages,
        queue_page,
    )));
    lifecycle.borrow().initialize_all();

    let nav = std::rc::Rc::new(std::cell::RefCell::new(NavigationManager::new(
        initial_main_page,
        initial_settings_page,
    )));

    nav.borrow().sync_main_ui(main_window);
    lifecycle.borrow_mut().update_all_visibility(&nav.borrow());

    NavigationManager::setup_page_navigation(main_window, lifecycle.clone(), nav);

    setup_song_cbs(main_window, state_manager, lifecycle);
    setup_player_events(main_window, state_manager);
    settings::setup_settings(main_window, state_manager);
    updater::setup_updater(main_window, state_manager);
    widevine::setup_widevine(main_window, state_manager);
    accounts::AccountsHandler::setup(main_window, state_manager);
    accounts::AccountsHandler::setup_uri_scheme(main_window, state_manager);
}

#[tracing::instrument(level = "debug", skip_all)]
fn setup_tracing() { logging::LogController::init_default_tracing(); }
