use rstest::fixture;
use state_manager::StateManager;
use tempdir::TempDir;
use types::plugin::PluginContext;

use crate::MainWindow;

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
pub fn main_window() -> MainWindow {
    i_slint_backend_testing::init_no_event_loop();
    MainWindow::new().expect("failed to create MainWindow")
}

pub struct TestSlintSmContext {
    pub _temp_dir: TempDir,
    pub sm: StateManager,
}

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
pub fn state_manager_fixture() -> TestSlintSmContext {
    let temp_dir = TempDir::new("moosync_slint_test").expect("failed to create temp dir");
    let test_dir = temp_dir.path().to_path_buf();
    let context = PluginContext {
        data_dir: test_dir.clone(),
        cache_dir: test_dir.clone(),
        tmp_dir: test_dir.clone(),
        #[cfg(target_os = "android")]
        android_context: types::android::AndroidJNIContext::default(),
    };
    let sm = StateManager::new_with_context(context).expect("failed to create state manager");
    TestSlintSmContext {
        _temp_dir: temp_dir,
        sm,
    }
}

#[macro_export]
macro_rules! integration_test {
    ($($test_name:ident => $async_fn:ident),* $(,)?) => {
        $(
            #[test]
            #[tracing_test::traced_test]
            #[tracing::instrument(level = "debug", skip_all)]
            fn $test_name() {
                $crate::test_utils::integration::run_slint_test(stringify!($test_name), $async_fn);
            }
        )*
    };
}

#[macro_export]
macro_rules! parameterized_test {
    ($handler_fn:ident, $(($test_name:ident, $($arg:expr),* $(,)?)),* $(,)?) => {
        $(
            #[test]
            #[tracing_test::traced_test]
            #[tracing::instrument(level = "debug", skip_all)]
            fn $test_name() {
                $crate::test_utils::integration::run_slint_test(stringify!($test_name), |mw, sm| $handler_fn(mw, sm, $($arg),*));
            }
        )*
    };
}

pub mod integration {
    use std::{
        env, fs,
        path::{Path, PathBuf},
        time::{Duration, Instant},
    };

    use extensions_proto::moosync::types::{
        ExtensionManifest, ExtensionProviderScope, HostPermission, ManifestPermissions,
        PathPermission, ScopePermission,
    };
    use futures::FutureExt;
    use player_proto::moosync::types::RepeatMode;
    use preferences::keys::{CUSTOM_TITLEBAR, EXTENSION_REGISTRIES, THEME_REGISTRIES};
    use preferences_proto::moosync::types::{
        PreferenceItem, PreferenceValue, StringList, preference_value,
    };
    use prost::Message;
    use slint::{
        ComponentHandle, LogicalPosition, ModelRc, PhysicalSize, VecModel,
        platform::{Key, PointerEventButton, WindowEvent},
    };
    use songs_proto::moosync::types::{
        Album, Artist, Genre, GetSongOptions, InnerSong, Playlist, SearchableSong, Song, SongType,
    };
    use state_manager::StateManager;
    use types::prelude::ScopePermissionExt;

    use crate::{
        AccountsProps, AlbumContentPageProps, AlbumsPageProps, AllSongsPageProps, AppCallbacks,
        ArtistContentPageProps, ArtistsPageProps, ExtensionDetailsState, ExtensionsPageProps,
        ExtensionsPreferenceProps, GenreContentPageProps, LogoutConfirmState, MainWindow,
        OAuthState, Pages, PlayerProps, PlaylistContentPageProps, PlaylistsPageProps,
        QueuePageProps, SavePlaylistState, SaveThemeState, SearchPageProps, SettingsPages,
        SettingsState, SongModel, ThemesPageProps, UpdaterState, UpdaterUiStatus,
        WebviewLoginState, WindowInfo, setup_ui, test_utils::state_manager_fixture,
    };
    pub use crate::{integration_test, parameterized_test};

    pub type TestFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'static>>;
    pub type TestFn = Box<dyn FnOnce(MainWindow, StateManager) -> TestFuture + Send + 'static>;
    pub type Task = (
        &'static str,
        TestFn,
        std::sync::mpsc::Sender<std::thread::Result<()>>,
    );

    static RUNNER: std::sync::OnceLock<tokio::sync::mpsc::UnboundedSender<Task>> =
        std::sync::OnceLock::new();

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn runtime() -> &'static tokio::runtime::Runtime {
        static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
        RUNTIME.get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .unwrap()
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn runner() -> &'static tokio::sync::mpsc::UnboundedSender<Task> {
        RUNNER.get_or_init(|| {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Task>();

            std::thread::Builder::new()
                .name("slint_test_runner".into())
                .spawn(move || {
                    let _guard = runtime().enter();
                    i_slint_backend_testing::init_integration_test_with_system_time();

                    let fixture = state_manager_fixture();
                    let state_manager = fixture.sm.clone();
                    let main_window = MainWindow::new().unwrap();

                    main_window
                        .window()
                        .set_size(slint::PhysicalSize::new(1920, 1080));
                    main_window.global::<WindowInfo>().set_window_width(1920.0);
                    main_window.global::<WindowInfo>().set_window_height(1080.0);

                    runtime().block_on(async {
                        setup_test_context(&state_manager).await;
                        setup_ui(&main_window, &state_manager);
                    });

                    slint::spawn_local(async move {
                        let _fixture = fixture;
                        while let Some((test_name, test_fn, result_tx)) = rx.recv().await {
                            let mw = main_window.clone_strong();
                            let sm = state_manager.clone();
                            let res = std::panic::AssertUnwindSafe(async move {
                                reset_test_state(&mw, &sm).await;
                                let test_future = test_fn(mw, sm);

                                if tokio::time::timeout(Duration::from_secs(30), test_future)
                                    .await
                                    .is_err()
                                {
                                    panic!("Test {} timed out after 30s", test_name);
                                }
                            })
                            .catch_unwind()
                            .await;

                            let _ = result_tx.send(res);
                        }
                    })
                    .unwrap();

                    slint::run_event_loop().unwrap();
                })
                .expect("failed to spawn slint runner");

            tx
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn reset_test_extensions(state_manager: &StateManager) {
        let ext_handler = state_manager.get_extension_handler();
        runtime().block_on(async {
            for detail in ext_handler.get_installed_extensions() {
                let _ = ext_handler.remove_extension(detail.package_name).await;
            }
            if let Ok(entries) = fs::read_dir(&ext_handler.extensions_dir) {
                for entry in entries.flatten() {
                    if entry.path().is_dir() {
                        let _ = fs::remove_dir_all(entry.path());
                    }
                }
            }
            let _ = ext_handler.find_new_extensions().await;
        });
        ext_handler.set_remote_manifests(Vec::new());
        ext_handler.trigger_extensions_updated();
        ext_handler.trigger_accounts_updated(None);
        ext_handler.trigger_preferences_updated(String::new());
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn reset_test_database(state_manager: &StateManager) {
        let database = state_manager.get_database();
        runtime().block_on(async move {
            if let Ok(songs) = database
                .get_songs_by_options(GetSongOptions {
                    song: Some(SearchableSong::default()),
                    ..Default::default()
                })
                .await
            {
                let ids: Vec<String> = songs
                    .into_iter()
                    .filter_map(|s| s.song.and_then(|is| is.id))
                    .collect();
                if !ids.is_empty() {
                    let _ = database.remove_songs(&ids).await;
                }
            }
            if let Ok(playlists) = database.get_playlists(Playlist::default(), false).await {
                for p in playlists {
                    if let Some(id) = p.playlist_id {
                        let _ = database.remove_playlist(&id).await;
                    }
                }
            }
        });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn reset_test_player(state_manager: &StateManager) {
        let ph = state_manager.get_player_handler();
        ph.clear_queue().await;
        ph.clear_queue().await;
        let _ = ph.pause().await;
        ph.player_data.set_repeat_mode(RepeatMode::RepeatNone);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn reset_test_ui(main_window: &MainWindow) {
        let dismiss_pos = LogicalPosition::new(1.0, 100.0);
        let window = main_window.window();
        window.dispatch_event(WindowEvent::PointerPressed {
            position: dismiss_pos,
            button: PointerEventButton::Left,
        });
        window.dispatch_event(WindowEvent::PointerReleased {
            position: dismiss_pos,
            button: PointerEventButton::Left,
        });
        window.dispatch_event(WindowEvent::KeyPressed {
            text: Key::Escape.into(),
        });
        window.dispatch_event(WindowEvent::KeyReleased {
            text: Key::Escape.into(),
        });
        main_window.global::<WindowInfo>().set_is_maximized(false);
        window.set_maximized(false);
        window.set_size(PhysicalSize::new(1920, 1080));
        main_window.global::<WindowInfo>().set_window_width(1920.0);
        main_window.global::<WindowInfo>().set_window_height(1080.0);
        main_window
            .global::<AccountsProps>()
            .set_show_accounts(false);
        main_window
            .global::<LogoutConfirmState>()
            .set_show_modal(false);
        main_window
            .global::<SettingsState>()
            .set_show_settings(false);
        main_window
            .global::<SettingsState>()
            .set_settings_mounted(false);
        main_window
            .global::<SettingsState>()
            .set_active_page(SettingsPages::Paths);
        main_window.global::<QueuePageProps>().set_show_queue(false);
        main_window
            .global::<QueuePageProps>()
            .set_playback_source("".into());
        main_window
            .global::<QueuePageProps>()
            .set_cache_status("".into());
        main_window
            .global::<QueuePageProps>()
            .set_show_lyrics(false);
        main_window.global::<QueuePageProps>().set_active_tab(0);
        main_window
            .global::<QueuePageProps>()
            .set_active_lyric_index(-1);
        main_window.global::<QueuePageProps>().set_has_lyrics(false);
        main_window.global::<QueuePageProps>().set_is_synced(false);
        main_window
            .global::<QueuePageProps>()
            .set_lyrics_loading(false);
        main_window
            .global::<QueuePageProps>()
            .set_lyrics_offset_ms(0);
        main_window
            .global::<QueuePageProps>()
            .set_lyrics_lines(ModelRc::new(VecModel::default()));
        main_window
            .global::<OAuthState>()
            .set_show_oauth_modal(false);
        let webview_login_state = main_window.global::<WebviewLoginState>();
        webview_login_state.set_show_modal(false);
        webview_login_state.set_is_running(false);
        webview_login_state.set_consent_checked(false);
        webview_login_state.set_session_id("".into());
        let updater_state = main_window.global::<UpdaterState>();
        updater_state.set_is_supported(false);
        updater_state.set_install_source_label("Development build".into());
        updater_state.set_status(UpdaterUiStatus::Unsupported);
        updater_state.set_show_modal(false);
        updater_state.set_has_update_badge(false);
        updater_state.set_available_version("".into());
        updater_state.set_release_notes("".into());
        updater_state.set_release_url("".into());
        updater_state.set_published_date("".into());
        updater_state.set_is_prerelease(false);
        updater_state.set_download_progress(0.0);
        updater_state.set_download_progress_text("".into());
        updater_state.set_error_message("".into());
        updater_state.set_auto_check_enabled(true);
        updater_state.set_include_prereleases(false);
        main_window
            .global::<SavePlaylistState>()
            .set_show_modal(false);
        main_window.global::<PlayerProps>().set_playing(false);
        main_window
            .global::<PlayerProps>()
            .set_current_song(SongModel::default());
        main_window.global::<PlayerProps>().set_repeat_mode(0);
        main_window
            .global::<QueuePageProps>()
            .set_queue(ModelRc::new(VecModel::default()));
        main_window
            .global::<QueuePageProps>()
            .set_autoplay_queue(ModelRc::new(VecModel::default()));
        main_window
            .global::<AccountsProps>()
            .set_accounts(ModelRc::new(VecModel::default()));
        main_window
            .global::<AllSongsPageProps>()
            .set_songs(ModelRc::new(VecModel::default()));
        main_window
            .global::<AlbumsPageProps>()
            .set_albums(ModelRc::new(VecModel::default()));
        main_window
            .global::<ArtistsPageProps>()
            .set_artists(ModelRc::new(VecModel::default()));
        main_window
            .global::<PlaylistsPageProps>()
            .set_playlists(ModelRc::new(VecModel::default()));
        main_window
            .global::<PlaylistContentPageProps>()
            .set_songs(ModelRc::new(VecModel::default()));
        main_window
            .global::<PlaylistContentPageProps>()
            .set_extension_providers(ModelRc::new(VecModel::default()));
        main_window
            .global::<AlbumContentPageProps>()
            .set_songs(ModelRc::new(VecModel::default()));
        main_window
            .global::<AlbumContentPageProps>()
            .set_extension_providers(ModelRc::new(VecModel::default()));
        main_window
            .global::<ArtistContentPageProps>()
            .set_songs(ModelRc::new(VecModel::default()));
        main_window
            .global::<ArtistContentPageProps>()
            .set_extension_providers(ModelRc::new(VecModel::default()));
        main_window
            .global::<GenreContentPageProps>()
            .set_songs(ModelRc::new(VecModel::default()));
        main_window
            .global::<SearchPageProps>()
            .set_search_query("".into());
        main_window
            .global::<SearchPageProps>()
            .set_provider_results(ModelRc::new(VecModel::default()));
        main_window.global::<SearchPageProps>().set_active_tab(0);
        main_window
            .global::<SearchPageProps>()
            .set_selected_provider(0);
        main_window
            .global::<ExtensionsPreferenceProps>()
            .set_extension_preferences(ModelRc::new(VecModel::default()));
        main_window
            .global::<ExtensionsPageProps>()
            .set_extensions(ModelRc::new(VecModel::default()));
        main_window
            .global::<ExtensionsPageProps>()
            .set_is_refreshing_registries(false);
        main_window
            .global::<ThemesPageProps>()
            .set_available_themes(ModelRc::new(VecModel::default()));
        main_window
            .global::<ThemesPageProps>()
            .set_theme_constants(ModelRc::new(VecModel::default()));
        main_window.global::<SaveThemeState>().set_show_modal(false);
        main_window
            .global::<ExtensionDetailsState>()
            .set_show_modal(false);
        main_window
            .global::<ExtensionDetailsState>()
            .set_show_install_prompt(false);
        main_window
            .global::<AppCallbacks>()
            .invoke_settings_toggled(false);
        main_window
            .global::<AppCallbacks>()
            .invoke_settings_active_page_changed(SettingsPages::Paths);
        main_window
            .global::<AppCallbacks>()
            .invoke_queue_toggled(false);
        main_window
            .global::<AppCallbacks>()
            .invoke_lyrics_visibility_changed(false);
        main_window
            .global::<AppCallbacks>()
            .invoke_active_page_changed(Pages::AllSongs);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn reset_test_state(main_window: &MainWindow, state_manager: &StateManager) {
        await_cleanup_handles().await;
        reset_test_extensions(state_manager);
        reset_test_database(state_manager);
        reset_test_player(state_manager).await;
        if let Err(err) = state_manager
            .get_preference_config()
            .remove(&CUSTOM_TITLEBAR)
        {
            tracing::error!("Failed to reset custom titlebar preference: {:?}", err);
        }
        crate::settings::themes::apply_saved_custom_titlebar(main_window, state_manager);
        main_window.global::<WindowInfo>().set_is_maximized(false);
        main_window.window().set_maximized(false);
        main_window.window().set_minimized(false);
        reset_test_ui(main_window);
        tokio::time::sleep(Duration::from_millis(260)).await;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn run_slint_test<F, Fut>(test_name: &'static str, test_fn: F)
    where
        F: FnOnce(MainWindow, StateManager) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + 'static,
    {
        let (tx, rx) = std::sync::mpsc::channel();
        let boxed_fn: TestFn = Box::new(move |mw, sm| Box::pin(test_fn(mw, sm)));

        runner()
            .send((test_name, boxed_fn, tx))
            .expect("failed to send task to slint runner");

        match rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(panic_err)) => {
                if let Some(s) = panic_err.downcast_ref::<&str>() {
                    eprintln!("SLINT TEST PANIC in {test_name}: {s}");
                } else if let Some(s) = panic_err.downcast_ref::<String>() {
                    eprintln!("SLINT TEST PANIC in {test_name}: {s}");
                } else {
                    eprintln!("SLINT TEST PANIC in {test_name}: (unknown payload)");
                }
                std::panic::resume_unwind(panic_err);
            }
            Err(e) => {
                panic!("runner panicked before completing test: {:?}", e);
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn wait_until_timeout<F>(timeout: Duration, mut condition: F) -> bool
    where
        F: FnMut() -> bool,
    {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if condition() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        condition()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn wait_until<F>(condition: F) -> bool
    where
        F: FnMut() -> bool,
    {
        wait_until_timeout(Duration::from_secs(14), condition).await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn wait_until_timeout_async<F, Fut>(timeout: Duration, mut condition: F) -> bool
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if condition().await {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        condition().await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn wait_until_async<F, Fut>(condition: F) -> bool
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        wait_until_timeout_async(Duration::from_secs(14), condition).await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn click_element(handle: &i_slint_backend_testing::ElementHandle) {
        handle
            .single_click(slint::platform::PointerEventButton::Left)
            .await;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn setup_test_context(state_manager: &StateManager) {
        let preferences = state_manager.get_preference_config();
        for registry in [&*EXTENSION_REGISTRIES, &*THEME_REGISTRIES] {
            if let Err(err) = preferences.save(PreferenceItem {
                id: registry.id.clone(),
                value: Some(PreferenceValue {
                    value: Some(preference_value::Value::ListValue(StringList {
                        values: Vec::new(),
                    })),
                }),
                ..registry.clone()
            }) {
                tracing::error!(
                    "Failed to clear default registry {} in test setup: {:?}",
                    registry.id,
                    err
                );
            }
        }
        state_manager.setup().await;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn create_test_song(id: &str, title: &str, album: &str, artist: &str) -> Song {
        Song {
            song: Some(InnerSong {
                id: Some(id.to_string()),
                title: Some(title.to_string()),
                playback_url: Some(songs_proto::moosync::types::PlaybackUrl {
                    url: format!("https://example.com/{}", id),
                    ..Default::default()
                }),
                path: Some(format!("/music/{}.mp3", id)),
                r#type: SongType::Local.into(),
                duration: Some(songs_proto::duration_proto::google::protobuf::Duration {
                    seconds: 180,
                    nanos: 0,
                }),
                ..Default::default()
            }),
            album: Some(Album {
                album_id: Some(format!("album_{}", id)),
                album_name: Some(album.to_string()),
                ..Default::default()
            }),
            artists: vec![Artist {
                artist_id: Some(format!("artist_{}", id)),
                artist_name: Some(artist.to_string()),
                ..Default::default()
            }],
            genre: vec![Genre {
                genre_id: Some(format!("genre_{}", id)),
                genre_name: Some("Rock".to_string()),
                ..Default::default()
            }],
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_sample_ext_path_for(subpath: &str) -> PathBuf {
        let runfiles_dir = env::var("TEST_SRCDIR").expect("TEST_SRCDIR must be set");
        let candidates = [
            PathBuf::from(&runfiles_dir).join(format!("_main/sample_extensions/{subpath}")),
            PathBuf::from(&runfiles_dir).join(format!("moosync/sample_extensions/{subpath}")),
            PathBuf::from(&runfiles_dir).join(format!("moosync_ext+/sample_extensions/{subpath}")),
            PathBuf::from(&runfiles_dir).join(format!("moosync_ext/sample_extensions/{subpath}")),
        ];
        candidates
            .iter()
            .find(|p| p.exists())
            .cloned()
            .unwrap_or_else(|| candidates[0].clone())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_sample_ext_path() -> PathBuf { get_sample_ext_path_for("default") }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_sample_msxt_path() -> PathBuf {
        let runfiles_dir = env::var("TEST_SRCDIR").expect("TEST_SRCDIR must be set");
        let candidates = [
            PathBuf::from(&runfiles_dir)
                .join("_main/sample_extensions/default/app.moosync.sample-universal.msxt"),
            PathBuf::from(&runfiles_dir)
                .join("moosync/sample_extensions/default/app.moosync.sample-universal.msxt"),
            PathBuf::from(&runfiles_dir)
                .join("moosync_ext+/sample_extensions/default/app.moosync.sample-universal.msxt"),
            PathBuf::from(&runfiles_dir)
                .join("moosync_ext/sample_extensions/default/app.moosync.sample-universal.msxt"),
        ];
        candidates
            .iter()
            .find(|p| p.exists())
            .cloned()
            .unwrap_or_else(|| candidates[0].clone())
    }

    static CLEANUP_HANDLES: std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>> =
        std::sync::Mutex::new(Vec::new());

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn await_cleanup_handles() {
        let handles: Vec<_> = CLEANUP_HANDLES.lock().unwrap().drain(..).collect();
        for handle in handles {
            let _ = handle.await;
        }
    }

    pub struct ExtensionFixture {
        pub ext_dir: PathBuf,
        pub package_name: String,
        pub state_manager: StateManager,
    }

    impl ExtensionFixture {
        #[tracing::instrument(level = "debug", skip_all)]
        pub async fn new(state_manager: &StateManager) -> Self {
            Self::new_with_name(state_manager, "app.moosync.sample", "Sample Extension").await
        }

        #[tracing::instrument(level = "debug", skip_all)]
        pub async fn new_empty(state_manager: &StateManager) -> Self {
            Self::new_from_subpath(
                state_manager,
                "empty",
                "app.moosync.sample.empty",
                "Empty Sample Extension",
            )
            .await
        }

        #[tracing::instrument(level = "debug", skip_all)]
        pub async fn new_with_name(
            state_manager: &StateManager,
            package_name: &str,
            display_name: &str,
        ) -> Self {
            Self::new_from_subpath(state_manager, "default", package_name, display_name).await
        }

        #[tracing::instrument(level = "debug", skip_all)]
        fn setup_fixture_files(
            ext_dir: &Path,
            subpath: &str,
            package_name: &str,
            display_name: &str,
        ) {
            fs::create_dir_all(ext_dir).unwrap();

            let src_ext_path = get_sample_ext_path_for(subpath);
            assert!(
                src_ext_path.exists(),
                "Source extension path does not exist: {:?}",
                src_ext_path
            );
            fs::copy(
                src_ext_path.join("sample_extension.wasm"),
                ext_dir.join("sample_extension.wasm"),
            )
            .unwrap();

            fs::write(
                ext_dir.join("icon.svg"),
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="red"/></svg>"#,
            )
            .unwrap();

            let scopes = if subpath == "empty" {
                vec![
                    ScopePermission::new(ExtensionProviderScope::Search, "Search"),
                    ScopePermission::new(ExtensionProviderScope::Accounts, "Accounts"),
                ]
            } else {
                vec![
                    ScopePermission::new(ExtensionProviderScope::Accounts, "Account login"),
                    ScopePermission::new(ExtensionProviderScope::Search, "Search tracks"),
                    ScopePermission::new(ExtensionProviderScope::Playlists, "Manage playlists"),
                    ScopePermission::new(
                        ExtensionProviderScope::PlaylistSongs,
                        "Manage playlist songs",
                    ),
                    ScopePermission::new(ExtensionProviderScope::ArtistSongs, "Fetch artist songs"),
                    ScopePermission::new(ExtensionProviderScope::AlbumSongs, "Fetch album songs"),
                    ScopePermission::new(ExtensionProviderScope::Lyrics, "Fetch lyrics"),
                    ScopePermission::new(
                        ExtensionProviderScope::SongContextMenu,
                        "Song context menu",
                    ),
                    ScopePermission::new(
                        ExtensionProviderScope::PlaylistContextMenu,
                        "Playlist context menu",
                    ),
                ]
            };

            let manifest = ExtensionManifest {
                package_name: package_name.to_string(),
                display_name: display_name.to_string(),
                version: "1.0.0".to_string(),
                extension_entry: "sample_extension.wasm".to_string(),
                description: Some("Sample Rust Extension".to_string()),
                icon: "icon.svg".to_string(),
                author: Some("Moosync".to_string()),
                permissions: Some(ManifestPermissions {
                    hosts: vec![
                        HostPermission {
                            host: "api.example.com".to_string(),
                            justification: "API access".to_string(),
                        },
                        HostPermission {
                            host: "*.moosync.app".to_string(),
                            justification: "Moosync sync".to_string(),
                        },
                    ],
                    paths: vec![
                        PathPermission {
                            source: "/music".to_string(),
                            target: "/media/music".to_string(),
                            justification: "Music files".to_string(),
                        },
                        PathPermission {
                            source: "/tmp/moosync".to_string(),
                            target: "/tmp/sandbox".to_string(),
                            justification: "Sandbox storage".to_string(),
                        },
                    ],
                    binaries: vec![],
                    webview_keys: vec![],
                }),
                scopes,
                ..Default::default()
            };
            fs::write(
                ext_dir.join("manifest.pb"),
                Message::encode_to_vec(&manifest),
            )
            .unwrap();
        }

        #[tracing::instrument(level = "debug", skip_all)]
        pub async fn new_from_subpath(
            state_manager: &StateManager,
            subpath: &str,
            package_name: &str,
            display_name: &str,
        ) -> Self {
            await_cleanup_handles().await;

            let ext_handler = state_manager.get_extension_handler();
            let ext_dir = ext_handler.extensions_dir.join(package_name);
            let ext_dir_clone = ext_dir.clone();
            let subpath_string = subpath.to_string();
            let package_name_string = package_name.to_string();
            let display_name_string = display_name.to_string();

            tokio::task::spawn_blocking(move || {
                Self::setup_fixture_files(
                    &ext_dir_clone,
                    &subpath_string,
                    &package_name_string,
                    &display_name_string,
                );
            })
            .await
            .unwrap();

            ext_handler
                .load_extension(&ext_dir.join("manifest.pb"), true)
                .await
                .unwrap();
            let loaded = wait_until(|| {
                ext_handler.get_active_extensions().iter().any(|e| {
                    let detail = e.get_extension_detail();
                    e.get_package_name() == package_name
                        && detail.has_started
                        && (package_name != "app.moosync.sample" || !detail.preferences.is_empty())
                })
            })
            .await;
            assert!(loaded);

            Self {
                ext_dir,
                package_name: package_name.to_string(),
                state_manager: state_manager.clone(),
            }
        }
    }

    impl Drop for ExtensionFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.ext_dir);
            let state_manager = self.state_manager.clone();
            let package_name = self.package_name.clone();
            let handle = runtime().spawn(async move {
                let ext_handler = state_manager.get_extension_handler();
                let _ = ext_handler.remove_extension(package_name).await;
            });
            CLEANUP_HANDLES.lock().unwrap().push(handle);
        }
    }
}
