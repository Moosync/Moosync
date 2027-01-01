use std::{
    cell::RefCell,
    env, fs,
    path::PathBuf,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::available_parallelism,
    time::Duration,
};

use database::relocate::relocate_container;
use extensions_proto::moosync::types::player_event::Event;
use slint::{ComponentHandle, Weak};
use state_manager::StateManager;
use tokio::runtime::{Builder, Handle};
use tracing::Instrument;

use crate::{
    MainWindow, Theme,
    accounts::on_deep_link,
    settings,
    settings::themes::{pending_system_window_insets, record_system_window_insets},
    setup_tracing, setup_ui,
};

/// Subfolder that makes the app's documents show up in the Files app, which
/// hides empty ones.
const MUSIC_FOLDER_NAME: &str = "Music";

thread_local! {
    static MAIN_WINDOW: RefCell<Option<Weak<MainWindow>>> = const { RefCell::new(None) };
}

/// Grace period before stopping LAN sync once iOS is both backgrounded and
/// paused, avoiding teardowns during track transitions or lock-screen toggles.
const BACKGROUND_STOP_GRACE: Duration = Duration::from_secs(5);

struct IosSyncLifecycle {
    handle: Handle,
    state_manager: StateManager,
    in_foreground: AtomicBool,
    is_playing: AtomicBool,
    stop_gen: AtomicU64,
}

impl IosSyncLifecycle {
    #[tracing::instrument(level = "debug", skip_all)]
    fn reconcile(&self) {
        let should_run =
            self.in_foreground.load(Ordering::SeqCst) || self.is_playing.load(Ordering::SeqCst);
        let gen = self.stop_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let state_manager = self.state_manager.clone();
        if should_run {
            let service = state_manager.get_lan_sync();
            self.handle.spawn(
                async move {
                    if service.config().enabled && !service.is_running() {
                        if let Err(err) = service.start().await {
                            tracing::error!(
                                "Failed to restart LAN sync on foreground/playback: {:?}",
                                err
                            );
                        }
                    }
                }
                .in_current_span(),
            );
            return;
        }

        self.handle.spawn(
            async move {
                tokio::time::sleep(BACKGROUND_STOP_GRACE).await;
                let Some(lifecycle) = LIFECYCLE_SYNC.get() else {
                    return;
                };
                if lifecycle.stop_gen.load(Ordering::SeqCst) != gen {
                    return;
                }
                if lifecycle.in_foreground.load(Ordering::SeqCst)
                    || lifecycle.is_playing.load(Ordering::SeqCst)
                    || state_manager
                        .get_player_handler()
                        .player_data
                        .is_playing()
                {
                    return;
                }
                state_manager.get_lan_sync().stop();
            }
            .in_current_span(),
        );
    }
}

static LIFECYCLE_SYNC: OnceLock<IosSyncLifecycle> = OnceLock::new();

#[tracing::instrument(level = "debug", skip_all)]
extern "C" fn on_lifecycle_changed(active: bool) {
    let Some(lifecycle) = LIFECYCLE_SYNC.get() else {
        return;
    };
    lifecycle.in_foreground.store(active, Ordering::SeqCst);
    let playing = lifecycle
        .state_manager
        .get_player_handler()
        .player_data
        .is_playing();
    lifecycle.is_playing.store(playing, Ordering::SeqCst);
    lifecycle.reconcile();
}

/// Points the platform directories at the only parts of the container that iOS
/// lets apps write to.
#[tracing::instrument(level = "debug", skip_all)]
fn prepare_directories() -> Option<PathBuf> {
    let home = env::var_os("HOME").map(PathBuf::from)?;
    let music = home.join("Documents").join(MUSIC_FOLDER_NAME);
    let support = home.join("Library/Application Support");
    let caches = home.join("Library/Caches");
    for dir in [&music, &support, &caches] {
        if let Err(err) = fs::create_dir_all(dir) {
            eprintln!("Failed to create {}: {err}", dir.display());
        }
    }
    // SAFETY: runs before any other thread exists.
    unsafe {
        env::set_var("XDG_DATA_HOME", &support);
        env::set_var("XDG_CONFIG_HOME", &support);
        env::set_var("XDG_STATE_HOME", &support);
        env::set_var("XDG_CACHE_HOME", &caches);
    }
    Some(home)
}

#[tracing::instrument(level = "debug", skip_all)]
fn apply_insets(main_window: &MainWindow) {
    let (top, bottom) = pending_system_window_insets();
    let theme = main_window.global::<Theme>();
    if let Some(top) = top {
        theme.set_mobileTopBarPaddingTop(top);
    }
    if let Some(bottom) = bottom {
        theme.set_mobileBottomBarPaddingBottom(bottom);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
extern "C" fn on_insets_changed(top: f32, bottom: f32) {
    record_system_window_insets(top, bottom);
    with_main_window(apply_insets);
}

/// Runs `callback` on the event loop with the main window.
#[tracing::instrument(level = "debug", skip_all)]
pub fn with_main_window<F: FnOnce(&MainWindow) + Send + 'static>(callback: F) {
    let result = slint::invoke_from_event_loop(move || {
        MAIN_WINDOW.with(|cell| {
            if let Some(main_window) = cell.borrow().as_ref().and_then(Weak::upgrade) {
                callback(&main_window);
            }
        });
    });
    if let Err(err) = result {
        tracing::error!("Failed to dispatch callback to Slint event loop: {:?}", err);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn run() {
    let home = prepare_directories();
    ios_bridge::audio::configure_session();
    ios_bridge::documents::restore_folder_access();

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
    tracing::debug!("Starting Moosync iOS...");

    if let Some(home) = home {
        let data_dir = home.join("Library/Application Support/moosync");
        let container = home.to_string_lossy();
        let relocation = relocate_container(&data_dir, &container);
        if let Err(err) = runtime.block_on(relocation.in_current_span()) {
            tracing::error!("Failed to relocate stored paths: {:?}", err);
        }
    }

    let main_window = MainWindow::new().expect("Failed to create the main window");
    let state_manager = StateManager::new().expect("StateManager::new failed");
    let initially_playing = state_manager.get_player_handler().player_data.is_playing();
    let _ = LIFECYCLE_SYNC.set(IosSyncLifecycle {
        handle: runtime.handle().clone(),
        state_manager: state_manager.clone(),
        in_foreground: AtomicBool::new(true),
        is_playing: AtomicBool::new(initially_playing),
        stop_gen: AtomicU64::new(0),
    });
    let _playback_lifecycle_sub = state_manager
        .get_player_handler()
        .player_data
        .on_player_event
        .listen(move |event| {
            let Some(lifecycle) = LIFECYCLE_SYNC.get() else {
                return;
            };
            match event.event {
                Some(Event::Play(_)) => {
                    lifecycle.is_playing.store(true, Ordering::SeqCst);
                    lifecycle.reconcile();
                }
                Some(Event::Pause(_)) | Some(Event::Ended(_)) => {
                    lifecycle.is_playing.store(false, Ordering::SeqCst);
                    lifecycle.reconcile();
                }
                _ => {}
            }
        });
    MAIN_WINDOW.with(|cell| *cell.borrow_mut() = Some(main_window.as_weak()));

    setup_ui(&main_window, &state_manager);
    runtime.block_on(async { state_manager.setup().await }.in_current_span());
    settings::apply_saved_language(&state_manager);

    ios_bridge::set_insets_handler(on_insets_changed);
    ios_bridge::set_deep_link_handler(on_deep_link);
    ios_bridge::set_lifecycle_handler(on_lifecycle_changed);

    main_window.show().expect("Failed to show the main window");
    runtime.block_on(async { state_manager.delayed_setup().await }.in_current_span());

    // UIKit takes over the main thread here and never returns.
    slint::run_event_loop().expect("Failed to run the event loop");
}
