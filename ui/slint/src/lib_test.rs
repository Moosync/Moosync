use std::{cell::Cell, fs, rc::Rc};

use extensions_proto::moosync::types::{ExtensionManifest, player_event::Event as PlayerEvent};
use i_slint_backend_testing::ElementHandle;
use image::{Rgba, RgbaImage};
use prost::Message;
use rstest::rstest;
use slint::{CloseRequestResponse, ComponentHandle, Model, ModelRc, VecModel};
use songs_proto::{
    duration_proto::google::protobuf::Duration as ProtoDuration,
    moosync::types::{InnerSong, Song},
};
use tracing_test::traced_test;

use crate::{
    AllSongsPageProps, AppCallbacks, AppProps, BottomBarCallbacks, CoverHelper,
    ExtensionProviderItem, MainWindow, Pages, PlayerProps, QueuePageProps, SettingsPages,
    SongDetailAction, SongModel, SongSortCriterion, Theme, TopBarProps, UtilCallbacks, WindowInfo,
    apply_updated_song_to_ui,
    pages::PageLifecycleManager,
    setup_song_list_helper, setup_ui,
    test_utils::{TestSlintSmContext, main_window, state_manager_fixture},
    update_player_event_props,
    utils::lazy_model::LazySongVecModel,
};

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_ui_get_all_pages_and_setup(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window: MainWindow = main_window;
    let state_manager = sm;

    let main_pages = PageLifecycleManager::get_main_pages(&main_window, &state_manager);
    for (_, page) in main_pages.iter() {
        page.initialize();
        page.on_show();
        page.on_hide();
    }
    let settings_pages = PageLifecycleManager::get_settings_pages(&main_window, &state_manager);
    for (_, page) in settings_pages.iter() {
        page.initialize();
        page.on_show();
        page.on_hide();
    }
    let queue_page = PageLifecycleManager::get_queue_page(&main_window, &state_manager);
    queue_page.initialize();
    queue_page.on_show();
    queue_page.on_hide();

    setup_ui(&main_window, &state_manager);

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Albums);
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Artists);
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Playlists);
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Genres);
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Explore);
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Search);
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::PlaylistContent);
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AlbumContent);
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::ArtistContent);
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::GenreContent);

    assert!(main_window.global::<TopBarProps>().get_can_go_back());
    assert!(!main_window.global::<TopBarProps>().get_can_go_forward());

    main_window.global::<AppCallbacks>().invoke_navigate_back();

    assert_eq!(
        main_window.global::<AppProps>().get_active_page(),
        Pages::ArtistContent
    );
    assert!(main_window.global::<TopBarProps>().get_can_go_back());
    assert!(main_window.global::<TopBarProps>().get_can_go_forward());

    main_window
        .global::<AppCallbacks>()
        .invoke_navigate_forward();

    assert_eq!(
        main_window.global::<AppProps>().get_active_page(),
        Pages::GenreContent
    );
    assert!(main_window.global::<TopBarProps>().get_can_go_back());
    assert!(!main_window.global::<TopBarProps>().get_can_go_forward());

    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Paths);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::System);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Extensions);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Themes);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Cache);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(false);

    main_window
        .global::<AppCallbacks>()
        .invoke_queue_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_queue_toggled(false);

    let song_model = SongModel::from(Song::default());
    main_window
        .global::<AppCallbacks>()
        .invoke_play_song(song_model.clone());
    main_window
        .global::<AppCallbacks>()
        .invoke_add_song_to_queue(song_model.clone());
    main_window
        .global::<AppCallbacks>()
        .invoke_song_detail_action(
            SongDetailAction::Play,
            ModelRc::new(VecModel::from(vec![song_model.clone()])),
        );
    main_window
        .global::<AppCallbacks>()
        .invoke_song_detail_action(
            SongDetailAction::AddToQueue,
            ModelRc::new(VecModel::from(vec![song_model.clone()])),
        );

    main_window
        .global::<BottomBarCallbacks>()
        .invoke_play_pause_clicked();
    main_window
        .global::<BottomBarCallbacks>()
        .invoke_toggle_repeat();
    main_window
        .global::<BottomBarCallbacks>()
        .invoke_next_song();
    main_window
        .global::<BottomBarCallbacks>()
        .invoke_prev_song();
    main_window
        .global::<BottomBarCallbacks>()
        .invoke_set_volume(75);
    main_window.global::<BottomBarCallbacks>().invoke_shuffle();
    main_window.global::<BottomBarCallbacks>().invoke_seek(30);

    let _ = main_window
        .global::<CoverHelper>()
        .invoke_fetch_cover_high(song_model.clone());
    let _ = main_window
        .global::<CoverHelper>()
        .invoke_fetch_cover_low(song_model.clone());

    let _ = main_window
        .global::<AppCallbacks>()
        .invoke_filter_and_sort_songs(
            ModelRc::new(LazySongVecModel::new(
                vec![song_model.clone()],
                64,
                0,
                std::env::temp_dir(),
                false,
            )),
            "test".into(),
            SongSortCriterion::Title,
            true,
        );

    assert_eq!(main_pages.len(), 11);
    assert_eq!(settings_pages.len(), 6);
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_update_player_event_props(main_window: MainWindow) {
    let player_props = main_window.global::<PlayerProps>();

    update_player_event_props(&player_props, &PlayerEvent::Play(Default::default()));
    assert!(player_props.get_playing());

    update_player_event_props(&player_props, &PlayerEvent::Pause(Default::default()));
    assert!(!player_props.get_playing());

    update_player_event_props(
        &player_props,
        &PlayerEvent::TimeUpdate(ProtoDuration {
            seconds: 125,
            nanos: 0,
        }),
    );
    assert_eq!(player_props.get_current_duration_ms(), 125_000);
    assert_eq!(player_props.get_current_pos_str().as_str(), "02:05");
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_util_callbacks_selection_and_validation(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window: MainWindow = main_window;
    let state_manager = sm;
    setup_ui(&main_window, &state_manager);

    let util_callbacks = main_window.global::<UtilCallbacks>();

    let indices = ModelRc::new(VecModel::from(vec![0, 2]));
    assert!(util_callbacks.invoke_is_index_selected(indices.clone(), 0));
    assert!(!util_callbacks.invoke_is_index_selected(indices.clone(), 1));
    assert!(util_callbacks.invoke_is_index_selected(indices.clone(), 2));

    let song1 = SongModel {
        id: "s1".into(),
        title: "Song 1".into(),
        ..Default::default()
    };
    let song2 = SongModel {
        id: "s2".into(),
        title: "Song 2".into(),
        ..Default::default()
    };
    let song3 = SongModel {
        id: "s3".into(),
        title: "Song 3".into(),
        ..Default::default()
    };
    let display_songs = ModelRc::new(VecModel::from(vec![song1, song2, song3]));

    let selected = util_callbacks.invoke_get_selected_songs(display_songs.clone(), indices);
    assert_eq!(selected.row_count(), 2);
    assert_eq!(selected.row_data(0).unwrap().id.as_str(), "s1");
    assert_eq!(selected.row_data(1).unwrap().id.as_str(), "s3");

    let empty_indices = ModelRc::default();
    let empty = util_callbacks.invoke_get_selected_songs(display_songs, empty_indices);
    assert_eq!(empty.row_count(), 0);

    let is_valid = util_callbacks.invoke_validate_input("123".into(), "^[0-9]+$".into());
    assert!(is_valid);

    let provider = ExtensionProviderItem {
        id: "ext1".into(),
        name: "Ext 1".into(),
        enabled: true,
    };
    let providers = ModelRc::new(VecModel::from(vec![provider]));
    assert!(util_callbacks.invoke_has_active_extension_providers(providers));

    let no_providers = ModelRc::default();
    assert!(!util_callbacks.invoke_has_active_extension_providers(no_providers));

    assert_eq!(
        util_callbacks
            .invoke_resolve_extension_icon("".into())
            .size()
            .width,
        0
    );
    assert_eq!(
        util_callbacks
            .invoke_resolve_extension_icon("nonexistent.ext".into())
            .size()
            .width,
        0
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_extension_icon_loads_and_invalidates_on_update(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    sm.setup().await;
    setup_song_list_helper(&main_window, &sm);
    let handler = sm.get_extension_handler();
    let ext_dir = handler.extensions_dir.join("app.test.cached_icon");
    fs::create_dir_all(&ext_dir).unwrap();
    fs::write(ext_dir.join("main.wasm"), b"wasm").unwrap();

    let mut img_v1 = RgbaImage::new(2, 2);
    img_v1.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
    img_v1.save(ext_dir.join("icon.png")).unwrap();
    let manifest = ExtensionManifest {
        moosync_extension: true,
        package_name: "app.test.cached_icon".to_string(),
        display_name: "Cached Icon".to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        icon: "icon.png".to_string(),
        ..Default::default()
    };
    let manifest_path = ext_dir.join("manifest.pb");
    fs::write(&manifest_path, manifest.encode_to_vec()).unwrap();
    handler.load_extension(&manifest_path, true).await.unwrap();

    let util_callbacks = main_window.global::<UtilCallbacks>();
    let first = util_callbacks.invoke_resolve_extension_icon("app.test.cached_icon".into());
    assert_eq!(first.size().width, 2);

    let mut img_v2 = RgbaImage::new(4, 4);
    img_v2.put_pixel(0, 0, Rgba([0, 255, 0, 255]));
    img_v2.save(ext_dir.join("icon_v2.png")).unwrap();
    let manifest_v2 = ExtensionManifest {
        moosync_extension: true,
        package_name: "app.test.cached_icon".to_string(),
        display_name: "Cached Icon".to_string(),
        version: "2.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        icon: "icon_v2.png".to_string(),
        ..Default::default()
    };
    fs::write(&manifest_path, manifest_v2.encode_to_vec()).unwrap();
    handler.load_extension(&manifest_path, true).await.unwrap();
    let refreshed = util_callbacks.invoke_resolve_extension_icon("app.test.cached_icon".into());
    assert_eq!(refreshed.size().width, 4);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_extension_icon_fetches_remote_manifest_icon(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    setup_song_list_helper(&main_window, &sm);
    let mut img = RgbaImage::new(3, 3);
    img.put_pixel(0, 0, Rgba([0, 0, 255, 255]));
    let mut cursor = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .unwrap();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "image/png")
                .set_body_bytes(cursor.into_inner()),
        )
        .mount(&server)
        .await;
    let handler = sm.get_extension_handler();
    let loaded = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let loaded_clone = std::sync::Arc::clone(&loaded);
    let _handle = handler.on_extension_icon_loaded.listen(move |pkg| {
        if pkg == "app.test.remote_ui_icon" {
            loaded_clone.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    });
    handler.set_remote_manifests(vec![ExtensionManifest {
        package_name: "app.test.remote_ui_icon".to_string(),
        display_name: "Remote UI Icon".to_string(),
        version: "1.0.0".to_string(),
        icon: format!("{}/icon.png", server.uri()),
        ..Default::default()
    }]);

    let util_callbacks = main_window.global::<UtilCallbacks>();
    let initial = util_callbacks.invoke_resolve_extension_icon("app.test.remote_ui_icon".into());
    for _ in 0..50 {
        if loaded.load(std::sync::atomic::Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let resolved = util_callbacks.invoke_resolve_extension_icon("app.test.remote_ui_icon".into());

    assert_eq!(initial.size().width, 0);
    assert_eq!(resolved.size().width, 3);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_apply_updated_song_to_ui(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let state_manager = sm;
    let cache_dir = state_manager.get_cache_dir();
    let initial_song = SongModel {
        id: "song-1".into(),
        title: "Old Title".into(),
        song_cover_path_low: "".into(),
        ..Default::default()
    };
    main_window
        .global::<PlayerProps>()
        .set_current_song(initial_song.clone());
    main_window
        .global::<AllSongsPageProps>()
        .set_songs(ModelRc::new(LazySongVecModel::new(
            vec![initial_song.clone()],
            40,
            40,
            cache_dir.clone(),
            false,
        )));
    main_window
        .global::<QueuePageProps>()
        .set_queue(ModelRc::new(LazySongVecModel::new(
            vec![initial_song],
            40,
            40,
            cache_dir,
            false,
        )));
    let updated = Song {
        song: Some(InnerSong {
            id: Some("song-1".to_string()),
            title: Some("New Title".to_string()),
            song_cover_path_low: Some("/new/cover.webp".to_string()),
            song_cover_path_high: Some("/new/cover_high.webp".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    apply_updated_song_to_ui(&main_window, &state_manager, SongModel::from(updated));

    let current_song = main_window.global::<PlayerProps>().get_current_song();
    assert_eq!(current_song.title.as_str(), "New Title");
    assert_eq!(current_song.song_cover_path_low.as_str(), "/new/cover.webp");
    let all_songs = main_window.global::<AllSongsPageProps>().get_songs();
    assert_eq!(all_songs.row_data(0).unwrap().title.as_str(), "New Title");
    let queue_songs = main_window.global::<QueuePageProps>().get_queue();
    assert_eq!(queue_songs.row_data(0).unwrap().title.as_str(), "New Title");
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_now_playing_track_info_truncates_within_width(main_window: MainWindow) {
    let long_title = "A".repeat(120);
    let long_artists = "B".repeat(120);
    let long_album = "C".repeat(120);

    main_window
        .window()
        .set_size(slint::LogicalSize::new(1000.0, 700.0));
    main_window
        .global::<PlayerProps>()
        .set_current_song(SongModel {
            id: "long-song-1".into(),
            title: long_title.clone().into(),
            artists_str: long_artists.clone().into(),
            album_name: long_album.clone().into(),
            extension: "ext.test".into(),
            ..Default::default()
        });

    let track_info_width = main_window.global::<Theme>().get_trackInfoWidth();

    let title_handles: Vec<i_slint_backend_testing::ElementHandle> =
        i_slint_backend_testing::ElementHandle::find_by_accessible_label(&main_window, &long_title)
            .collect();
    let artists_handles: Vec<i_slint_backend_testing::ElementHandle> =
        i_slint_backend_testing::ElementHandle::find_by_accessible_label(
            &main_window,
            &long_artists,
        )
        .collect();
    let album_handles: Vec<i_slint_backend_testing::ElementHandle> =
        i_slint_backend_testing::ElementHandle::find_by_accessible_label(&main_window, &long_album)
            .collect();

    assert!(!title_handles.is_empty());
    assert!(!artists_handles.is_empty());
    assert!(!album_handles.is_empty());
    assert!(
        title_handles[0].size().width < track_info_width,
        "title width {} should be < trackInfoWidth {}",
        title_handles[0].size().width,
        track_info_width
    );
    assert!(
        artists_handles[0].size().width < track_info_width,
        "artists width {} should be < trackInfoWidth {}",
        artists_handles[0].size().width,
        track_info_width
    );
    assert!(
        album_handles[0].size().width < track_info_width,
        "album width {} should be < trackInfoWidth {}",
        album_handles[0].size().width,
        track_info_width
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_window_controls_minimize_and_toggle_maximize(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    setup_ui(&main_window, &sm);
    let callbacks = main_window.global::<AppCallbacks>();

    callbacks.invoke_window_toggle_maximize();
    let maximized_prop = main_window.global::<WindowInfo>().get_is_maximized();
    let maximized_window = main_window.window().is_maximized();

    callbacks.invoke_window_toggle_maximize();
    let restored_prop = main_window.global::<WindowInfo>().get_is_maximized();
    let restored_window = main_window.window().is_maximized();

    callbacks.invoke_window_minimize();
    let minimized_window = main_window.window().is_minimized();

    assert!(maximized_prop);
    assert!(maximized_window);
    assert!(!restored_prop);
    assert!(!restored_window);
    assert!(minimized_window);
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_custom_titlebar_close_button_requests_close(main_window: MainWindow) {
    main_window.global::<WindowInfo>().set_custom_titlebar(true);
    let close_requested = Rc::new(Cell::new(false));
    let close_requested_cb = close_requested.clone();
    main_window.window().on_close_requested(move || {
        close_requested_cb.set(true);
        CloseRequestResponse::KeepWindowShown
    });

    let close_button = ElementHandle::find_by_accessible_label(&main_window, "Close Window")
        .next()
        .expect("Close Window button not found");
    close_button.invoke_accessible_default_action();

    assert!(close_requested.get());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resize_syncs_is_maximized_state(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    setup_ui(&main_window, &sm);
    let callbacks = main_window.global::<AppCallbacks>();

    main_window.window().set_maximized(true);
    callbacks.invoke_resize();
    let maximized_after_resize = main_window.global::<WindowInfo>().get_is_maximized();
    main_window.window().set_maximized(false);
    callbacks.invoke_resize();
    let restored_after_resize = main_window.global::<WindowInfo>().get_is_maximized();

    assert!(maximized_after_resize);
    assert!(!restored_after_resize);
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_custom_titlebar_hidden_unmounts_all_controls(main_window: MainWindow) {
    main_window
        .global::<WindowInfo>()
        .set_custom_titlebar(false);

    let hidden_logo = ElementHandle::find_by_accessible_label(&main_window, "Moosync Logo").count();
    let hidden_minimize =
        ElementHandle::find_by_accessible_label(&main_window, "Minimize Window").count();
    let hidden_maximize =
        ElementHandle::find_by_accessible_label(&main_window, "Maximize Window").count();
    let hidden_restore =
        ElementHandle::find_by_accessible_label(&main_window, "Restore Window").count();
    let hidden_close =
        ElementHandle::find_by_accessible_label(&main_window, "Close Window").count();

    main_window.global::<WindowInfo>().set_custom_titlebar(true);
    let shown_logo = ElementHandle::find_by_accessible_label(&main_window, "Moosync Logo").count();
    let shown_minimize =
        ElementHandle::find_by_accessible_label(&main_window, "Minimize Window").count();
    let shown_maximize =
        ElementHandle::find_by_accessible_label(&main_window, "Maximize Window").count();
    let shown_restore =
        ElementHandle::find_by_accessible_label(&main_window, "Restore Window").count();
    let shown_close = ElementHandle::find_by_accessible_label(&main_window, "Close Window").count();

    assert_eq!(hidden_logo, 0);
    assert_eq!(hidden_minimize, 0);
    assert_eq!(hidden_maximize, 0);
    assert_eq!(hidden_restore, 0);
    assert_eq!(hidden_close, 0);
    assert_eq!(shown_logo, 1);
    assert_eq!(shown_minimize, 1);
    assert_eq!(shown_maximize, 1);
    assert_eq!(shown_restore, 0);
    assert_eq!(shown_close, 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_custom_titlebar_maximize_button_switches_label_to_restore(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    setup_ui(&main_window, &sm);
    main_window.global::<WindowInfo>().set_custom_titlebar(true);

    let maximize_button = ElementHandle::find_by_accessible_label(&main_window, "Maximize Window")
        .next()
        .expect("Maximize Window button not found");
    maximize_button.invoke_accessible_default_action();
    let max_count_when_max =
        ElementHandle::find_by_accessible_label(&main_window, "Maximize Window").count();
    let restore_count_when_max =
        ElementHandle::find_by_accessible_label(&main_window, "Restore Window").count();
    let prop_when_max = main_window.global::<WindowInfo>().get_is_maximized();
    let restore_button = ElementHandle::find_by_accessible_label(&main_window, "Restore Window")
        .next()
        .expect("Restore Window button not found");
    restore_button.invoke_accessible_default_action();
    let max_count_when_restored =
        ElementHandle::find_by_accessible_label(&main_window, "Maximize Window").count();
    let restore_count_when_restored =
        ElementHandle::find_by_accessible_label(&main_window, "Restore Window").count();
    let prop_when_restored = main_window.global::<WindowInfo>().get_is_maximized();

    assert_eq!(max_count_when_max, 0);
    assert_eq!(restore_count_when_max, 1);
    assert!(prop_when_max);
    assert_eq!(max_count_when_restored, 1);
    assert_eq!(restore_count_when_restored, 0);
    assert!(!prop_when_restored);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_custom_titlebar_minimize_button_minimizes_window(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    setup_ui(&main_window, &sm);
    main_window.global::<WindowInfo>().set_custom_titlebar(true);

    let minimize_button = ElementHandle::find_by_accessible_label(&main_window, "Minimize Window")
        .next()
        .expect("Minimize Window button not found");
    minimize_button.invoke_accessible_default_action();

    assert!(main_window.window().is_minimized());
}
