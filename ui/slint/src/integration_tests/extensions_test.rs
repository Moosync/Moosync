use std::time::Duration;

use i_slint_backend_testing::ElementHandle;
use preferences::keys::{EXTENSION_REGISTRIES, PreferenceItemExt};
use slint::{ComponentHandle, LogicalPosition, Model, ModelRc, VecModel, platform::WindowEvent};
use slint_app::{
    AlbumContentPageProps, AlbumModel, AlbumsPageProps, AllSongsPageProps, AppCallbacks, AppProps,
    ArtistContentPageProps, ArtistModel, ArtistsPageProps, ExtensionDetailsState,
    ExtensionPreferenceGroup, ExtensionsPageProps, ExtensionsPreferenceProps, MainWindow, Pages,
    PlaylistContentPageProps, PlaylistModel, PlaylistsPageProps, PreferenceChange, PreferenceItem,
    PreferenceType, QueuePageProps, SettingsPages, SettingsState, StatusDotColor, StatusDotItem,
    test_utils::integration::{
        ExtensionFixture, create_test_song, get_sample_msxt_path, integration_test, wait_until,
        wait_until_async,
    },
};
use songs_proto::moosync::types::{GetSongOptions, Playlist, SearchableSong};
use state_manager::StateManager;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

// TODO: Re-enable extension preference tests once nested preference rendering
// in Settings > Extensions is stabilized in UI tests
/*
#[tracing::instrument(level = "debug", skip_all)]
async fn do_extension_preference_text_input(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(false);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(false);
    tokio::time::sleep(Duration::from_millis(50)).await;

    let _ext = ExtensionFixture::new(&state_manager).await;

    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::Extensions);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Extensions);

    let tab_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Settings Extensions")
            .next()
            .is_some()
    })
    .await;
    assert!(tab_found);
    let ext_tabs: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Settings Extensions").collect();
    if !ext_tabs.is_empty() {
        ext_tabs[0]
            .single_click(slint::platform::PointerEventButton::Left)
            .await;
    }

    let loaded = wait_until(|| {
        let groups = main_window
            .global::<ExtensionsPreferenceProps>()
            .get_extension_preferences();
        groups.row_count() > 0
            && groups
                .row_data(0)
                .is_some_and(|g| g.package_name == "app.moosync.sample" && g.preferences.row_count() == 2)
    })
    .await;
    assert!(loaded);

    let found =
        wait_until(|| ElementHandle::find_by_accessible_label(&main_window, "API Key").count() > 0)
            .await;
    assert!(found);

    let api_key_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "API Key").collect();
    assert!(!api_key_handles.is_empty());
    assert!(api_key_handles[0].is_valid());

    main_window
        .global::<AppCallbacks>()
        .invoke_preference_changed(PreferenceChange {
            id: "ext:app.moosync.sample:api_key".into(),
            value_string: "secret_value_xyz".into(),
            value_bool: false,
            value_number: 0.0,
            value_list: ModelRc::default(),
        });

    let start = std::time::Instant::now();
    let mut updated = false;
    while start.elapsed() < Duration::from_secs(5) {
        let config = state_manager.get_preference_config();
        if config
            .get("ext:app.moosync.sample:api_key")
            .and_then(|p| p.value::<String>())
            == Some("secret_value_xyz".to_string())
        {
            updated = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(updated);

    main_window
        .global::<SettingsState>()
        .set_show_settings(false);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(false);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_extension_preference_toggle(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(false);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(false);
    tokio::time::sleep(Duration::from_millis(50)).await;

    let _ext = ExtensionFixture::new(&state_manager).await;

    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::Extensions);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Extensions);

    let tab_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Settings Extensions")
            .next()
            .is_some()
    })
    .await;
    assert!(tab_found);
    let ext_tabs: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Settings Extensions").collect();
    if !ext_tabs.is_empty() {
        ext_tabs[0]
            .single_click(slint::platform::PointerEventButton::Left)
            .await;
    }

    let loaded = wait_until(|| {
        let groups = main_window
            .global::<ExtensionsPreferenceProps>()
            .get_extension_preferences();
        groups.row_count() > 0
            && groups
                .row_data(0)
                .is_some_and(|g| g.package_name == "app.moosync.sample" && g.preferences.row_count() == 2)
    })
    .await;
    assert!(loaded);

    let found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Enable Feature").count() > 0
    })
    .await;
    assert!(found);

    let toggle_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Enable Feature").collect();
    assert!(!toggle_handles.is_empty());
    assert!(toggle_handles[0].is_valid());

    main_window
        .global::<AppCallbacks>()
        .invoke_preference_changed(PreferenceChange {
            id: "ext:app.moosync.sample:enable_feature".into(),
            value_string: "".into(),
            value_bool: true,
            value_number: 0.0,
            value_list: ModelRc::default(),
        });

    let start = std::time::Instant::now();
    let mut updated = false;
    while start.elapsed() < Duration::from_secs(5) {
        let config = state_manager.get_preference_config();
        if config
            .get("ext:app.moosync.sample:enable_feature")
            .and_then(|p| p.value::<bool>())
            == Some(true)
        {
            updated = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(updated);

    main_window
        .global::<SettingsState>()
        .set_show_settings(false);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(false);
}
*/

#[tracing::instrument(level = "debug", skip_all)]
async fn do_playlists_extension_integration(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let song = create_test_song("p1", "Local Song", "Local Album", "Local Artist");
    database.insert_songs(vec![song.clone()]).await.unwrap();
    let playlist = Playlist {
        playlist_id: Some("pl_local".into()),
        playlist_name: "Local Playlist".into(),
        ..Default::default()
    };
    database
        .create_playlist_with_songs(playlist, &[song])
        .await
        .unwrap();

    let _ext = ExtensionFixture::new(&state_manager).await;

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Playlists);

    let loaded = wait_until(|| {
        let playlists = main_window.global::<PlaylistsPageProps>().get_playlists();
        playlists.row_count() == 3
    })
    .await;

    assert!(loaded);
    assert_eq!(
        main_window
            .global::<PlaylistsPageProps>()
            .get_playlists()
            .row_count(),
        3
    );

    let found_local = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Local Playlist").count() > 0
    })
    .await;
    assert!(found_local);

    let found_ext1 = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Extension Playlist 1").count() > 0
    })
    .await;
    assert!(found_ext1);

    let found_ext2 = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Extension Playlist 2").count() > 0
    })
    .await;
    assert!(found_ext2);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_extension_content_toggle_provider_off(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let database = state_manager.get_database();
    let song = create_test_song("p_ext_t", "Local Song", "Local Album", "Local Artist");
    database.insert_songs(vec![song.clone()]).await.unwrap();
    let playlist = Playlist {
        playlist_name: "Toggle Playlist".into(),
        ..Default::default()
    };
    let playlist_id = database.create_playlist(playlist).await.unwrap();
    database
        .add_to_playlist(&playlist_id, &[song])
        .await
        .unwrap();

    let _ext = ExtensionFixture::new(&state_manager).await;

    main_window
        .global::<PlaylistsPageProps>()
        .set_selected_playlist(PlaylistModel {
            id: playlist_id.into(),
            title: "Toggle Playlist".into(),
            ..Default::default()
        });
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::PlaylistContent);

    let initial = wait_until(|| {
        main_window
            .global::<PlaylistContentPageProps>()
            .get_extension_providers()
            .row_count()
            == 1
            && main_window
                .global::<PlaylistContentPageProps>()
                .get_songs()
                .row_count()
                == 1
    })
    .await;
    assert!(initial);

    main_window
        .global::<AppCallbacks>()
        .invoke_toggle_playlist_content_extension("app.moosync.sample".into(), true);

    let loaded = wait_until(|| {
        main_window
            .global::<PlaylistContentPageProps>()
            .get_songs()
            .row_count()
            >= 26
    })
    .await;
    assert!(loaded);

    main_window
        .global::<AppCallbacks>()
        .invoke_toggle_playlist_content_extension("app.moosync.sample".into(), false);

    let toggled_off = wait_until(|| {
        main_window
            .global::<PlaylistContentPageProps>()
            .get_songs()
            .row_count()
            == 1
    })
    .await;
    assert!(toggled_off);
    assert_eq!(
        main_window
            .global::<PlaylistContentPageProps>()
            .get_songs()
            .row_count(),
        1
    );

    let song1_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Playlist Song 1").collect();
    assert_eq!(song1_handles.len(), 0);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_extension_content_toggle_provider_on(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let database = state_manager.get_database();
    let song = create_test_song("p_ext_on", "Local Song", "Local Album", "Local Artist");
    database.insert_songs(vec![song.clone()]).await.unwrap();
    let playlist = Playlist {
        playlist_name: "Toggle Playlist On".into(),
        ..Default::default()
    };
    let playlist_id = database.create_playlist(playlist).await.unwrap();
    database
        .add_to_playlist(&playlist_id, &[song])
        .await
        .unwrap();

    let _ext = ExtensionFixture::new(&state_manager).await;

    main_window
        .global::<PlaylistsPageProps>()
        .set_selected_playlist(PlaylistModel {
            id: playlist_id.into(),
            title: "Toggle Playlist On".into(),
            ..Default::default()
        });
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::PlaylistContent);

    let initial = wait_until(|| {
        main_window
            .global::<PlaylistContentPageProps>()
            .get_extension_providers()
            .row_count()
            == 1
            && main_window
                .global::<PlaylistContentPageProps>()
                .get_songs()
                .row_count()
                == 1
    })
    .await;
    assert!(initial);

    main_window
        .global::<AppCallbacks>()
        .invoke_toggle_playlist_content_extension("app.moosync.sample".into(), true);

    let loaded = wait_until(|| {
        main_window
            .global::<PlaylistContentPageProps>()
            .get_songs()
            .row_count()
            >= 26
    })
    .await;
    assert!(loaded);

    main_window
        .global::<AppCallbacks>()
        .invoke_toggle_playlist_content_extension("app.moosync.sample".into(), false);

    let _ = wait_until(|| {
        main_window
            .global::<PlaylistContentPageProps>()
            .get_songs()
            .row_count()
            == 1
    })
    .await;

    main_window
        .global::<AppCallbacks>()
        .invoke_toggle_playlist_content_extension("app.moosync.sample".into(), true);

    let toggled_on = wait_until(|| {
        main_window
            .global::<PlaylistContentPageProps>()
            .get_songs()
            .row_count()
            >= 26
    })
    .await;
    assert!(toggled_on);
    assert!(
        main_window
            .global::<PlaylistContentPageProps>()
            .get_songs()
            .row_count()
            >= 26
    );

    let songs = main_window.global::<PlaylistContentPageProps>().get_songs();
    assert_eq!(
        songs.row_data(0).map(|s| s.title),
        Some("Local Song".into())
    );
    assert_eq!(
        songs.row_data(1).map(|s| s.title),
        Some("Playlist Song 1".into())
    );

    let found_song1 = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Playlist Song 1").count() > 0
    })
    .await;
    assert!(found_song1);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_artist_content_extension_toggle_and_open(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let database = state_manager.get_database();
    let song = create_test_song("art_ext", "Local Song", "Local Album", "Artist Ext");
    database.insert_songs(vec![song]).await.unwrap();
    let songs = database
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong {
                id: Some("art_ext".into()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    let artist_id = songs[0].artists[0].artist_id.clone().unwrap();

    let _ext = ExtensionFixture::new(&state_manager).await;

    main_window
        .global::<ArtistsPageProps>()
        .set_selected_artist(ArtistModel {
            id: artist_id.into(),
            title: "Artist Ext".into(),
            ..Default::default()
        });
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::ArtistContent);

    let initial = wait_until(|| {
        main_window
            .global::<ArtistContentPageProps>()
            .get_extension_providers()
            .row_count()
            == 1
            && main_window
                .global::<ArtistContentPageProps>()
                .get_songs()
                .row_count()
                == 1
    })
    .await;
    assert!(initial);

    main_window
        .global::<AppCallbacks>()
        .invoke_toggle_artist_content_extension("app.moosync.sample".into(), true);

    let ext_loaded = wait_until(|| {
        main_window
            .global::<ArtistContentPageProps>()
            .get_songs()
            .row_count()
            >= 26
    })
    .await;
    assert!(ext_loaded);
    assert!(
        main_window
            .global::<ArtistContentPageProps>()
            .get_songs()
            .row_count()
            >= 26
    );

    let found_artist_song = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Artist Song 1").count() > 0
    })
    .await;
    assert!(found_artist_song);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_album_content_extension_toggle_and_open(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let database = state_manager.get_database();
    let song = create_test_song("alb_ext", "Local Song", "Album Ext", "Local Artist");
    database.insert_songs(vec![song]).await.unwrap();
    let songs = database
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong {
                id: Some("alb_ext".into()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    let album_id = songs[0].album.as_ref().unwrap().album_id.clone().unwrap();

    let _ext = ExtensionFixture::new(&state_manager).await;

    main_window
        .global::<AlbumsPageProps>()
        .set_selected_album(AlbumModel {
            id: album_id.into(),
            title: "Album Ext".into(),
            ..Default::default()
        });
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AlbumContent);

    let initial = wait_until(|| {
        main_window
            .global::<AlbumContentPageProps>()
            .get_extension_providers()
            .row_count()
            == 1
            && main_window
                .global::<AlbumContentPageProps>()
                .get_songs()
                .row_count()
                == 1
    })
    .await;
    assert!(initial);

    main_window
        .global::<AppCallbacks>()
        .invoke_toggle_album_content_extension("app.moosync.sample".into(), true);

    let ext_loaded = wait_until(|| {
        main_window
            .global::<AlbumContentPageProps>()
            .get_songs()
            .row_count()
            >= 26
    })
    .await;
    assert!(ext_loaded);
    assert!(
        main_window
            .global::<AlbumContentPageProps>()
            .get_songs()
            .row_count()
            >= 26
    );

    let found_album_song = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Album Song 1").count() > 0
    })
    .await;
    assert!(found_album_song);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_extension_content_pagination_load_more(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let _ext = ExtensionFixture::new(&state_manager).await;

    main_window
        .global::<PlaylistsPageProps>()
        .set_selected_playlist(PlaylistModel {
            id: "sample_playlist_1".into(),
            title: "Sample Playlist".into(),
            extension: "app.moosync.sample".into(),
            ..Default::default()
        });
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::PlaylistContent);

    let loaded = wait_until(|| {
        main_window
            .global::<PlaylistContentPageProps>()
            .get_songs()
            .row_count()
            >= 25
    })
    .await;
    assert!(loaded);

    let found_song1 = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Playlist Song 1").count() > 0
    })
    .await;
    assert!(found_song1);

    main_window
        .global::<AppCallbacks>()
        .invoke_load_more_playlist_content();

    let paginated = wait_until(|| {
        main_window
            .global::<PlaylistContentPageProps>()
            .get_songs()
            .row_count()
            >= 50
    })
    .await;
    assert!(paginated);
    assert!(
        main_window
            .global::<PlaylistContentPageProps>()
            .get_songs()
            .row_count()
            >= 50
    );

    let songs = main_window.global::<PlaylistContentPageProps>().get_songs();
    assert_eq!(
        songs.row_data(25).map(|s| s.title),
        Some("Playlist Song 26".into())
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_multiple_extensions_pagination_integration(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let _ext1 =
        ExtensionFixture::new_with_name(&state_manager, "app.moosync.sample.one", "Sample 1").await;
    let _ext2 =
        ExtensionFixture::new_with_name(&state_manager, "app.moosync.sample.two", "Sample 2").await;

    main_window
        .global::<PlaylistsPageProps>()
        .set_selected_playlist(PlaylistModel {
            id: "sample_playlist_multi".into(),
            title: "Multi Extension Playlist".into(),
            ..Default::default()
        });
    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::PlaylistContent);

    let _ = wait_until(|| {
        main_window
            .global::<PlaylistContentPageProps>()
            .get_extension_providers()
            .row_count()
            == 2
    })
    .await;

    main_window
        .global::<AppCallbacks>()
        .invoke_toggle_playlist_content_extension("app.moosync.sample.one".into(), true);
    main_window
        .global::<AppCallbacks>()
        .invoke_toggle_playlist_content_extension("app.moosync.sample.two".into(), true);

    let initial_loaded = wait_until(|| {
        main_window
            .global::<PlaylistContentPageProps>()
            .get_songs()
            .row_count()
            >= 50
    })
    .await;
    assert!(initial_loaded);

    let found_song1 = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Playlist Song 1").count() > 0
    })
    .await;
    assert!(found_song1);

    main_window
        .global::<AppCallbacks>()
        .invoke_load_more_playlist_content();

    let fully_paginated = wait_until(|| {
        main_window
            .global::<PlaylistContentPageProps>()
            .get_songs()
            .row_count()
            >= 100
    })
    .await;
    assert!(fully_paginated);
    assert!(
        main_window
            .global::<PlaylistContentPageProps>()
            .get_songs()
            .row_count()
            >= 100
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_extension_details_modal_lifecycle(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(false);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(false);
    tokio::time::sleep(Duration::from_millis(50)).await;

    let _ext = ExtensionFixture::new(&state_manager).await;

    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::Extensions);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Extensions);

    let tab_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Settings Extensions")
            .next()
            .is_some()
    })
    .await;
    assert!(tab_found);
    let ext_tabs: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Settings Extensions").collect();
    if !ext_tabs.is_empty() {
        ext_tabs[0]
            .single_click(slint::platform::PointerEventButton::Left)
            .await;
    }

    let exts_loaded = wait_until(|| {
        let exts = main_window.global::<ExtensionsPageProps>().get_extensions();
        exts.row_count() > 0
            && exts
                .row_data(0)
                .is_some_and(|e| e.package_name == "app.moosync.sample")
    })
    .await;
    assert!(exts_loaded);
    tokio::time::sleep(Duration::from_millis(300)).await;

    let info_btn_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Extension Details")
            .next()
            .is_some()
    })
    .await;
    assert!(info_btn_found);

    let info_btn_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Extension Details").collect();
    assert_eq!(info_btn_handles.len(), 1);
    assert!(info_btn_handles[0].is_valid());

    // TODO: Open modal by clicking the info button through the UI once nested
    // ListView click hit-testing is resolved
    let exts = main_window.global::<ExtensionsPageProps>().get_extensions();
    let ext_item = exts.row_data(0).unwrap();
    main_window
        .global::<ExtensionDetailsState>()
        .set_item(ext_item);
    main_window
        .global::<ExtensionDetailsState>()
        .set_show_install_prompt(false);
    main_window
        .global::<ExtensionDetailsState>()
        .set_show_modal(true);

    let modal_opened = wait_until(|| {
        main_window
            .global::<ExtensionDetailsState>()
            .get_show_modal()
    })
    .await;
    assert!(modal_opened);

    let close_btn_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Close Extension Details")
            .next()
            .is_some()
    })
    .await;
    assert!(close_btn_found);

    let close_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Close Extension Details").collect();
    assert_eq!(close_handles.len(), 1);
    assert!(close_handles[0].is_valid());

    let details_state = main_window.global::<ExtensionDetailsState>();
    assert!(details_state.get_show_modal());
    assert_eq!(details_state.get_item().package_name, "app.moosync.sample");
    assert_eq!(details_state.get_item().network_permissions.row_count(), 2);
    assert_eq!(
        details_state.get_item().filesystem_permissions.row_count(),
        2
    );

    let host1_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Network Host: api.example.com")
            .next()
            .is_some()
    })
    .await;
    assert!(host1_found);

    let host2_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Network Host: *.moosync.app")
            .next()
            .is_some()
    })
    .await;
    assert!(host2_found);

    let path1_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(
            &main_window,
            "Filesystem Path: /music -> /media/music",
        )
        .next()
        .is_some()
    })
    .await;
    assert!(path1_found);

    let path2_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(
            &main_window,
            "Filesystem Path: /tmp/moosync -> /tmp/sandbox",
        )
        .next()
        .is_some()
    })
    .await;
    assert!(path2_found);

    let accounts_scope_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Scope: Accounts")
            .next()
            .is_some()
    })
    .await;
    assert!(accounts_scope_found);

    let search_scope_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Scope: Search")
            .next()
            .is_some()
    })
    .await;
    assert!(search_scope_found);

    let playlists_scope_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Scope: Playlists")
            .next()
            .is_some()
    })
    .await;
    assert!(playlists_scope_found);

    let playlist_songs_scope_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Scope: Playlist Songs")
            .next()
            .is_some()
    })
    .await;
    assert!(playlist_songs_scope_found);

    let artist_songs_scope_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Scope: Artist Songs")
            .next()
            .is_some()
    })
    .await;
    assert!(artist_songs_scope_found);

    let album_songs_scope_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Scope: Album Songs")
            .next()
            .is_some()
    })
    .await;
    assert!(album_songs_scope_found);

    let lyrics_scope_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Scope: Lyrics")
            .next()
            .is_some()
    })
    .await;
    assert!(lyrics_scope_found);

    let song_menu_scope_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Scope: Song Context Menu")
            .next()
            .is_some()
    })
    .await;
    assert!(song_menu_scope_found);

    main_window
        .window()
        .dispatch_event(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(960.0, 540.0),
            delta_x: 0.0,
            delta_y: -400.0,
        });

    let playlist_menu_scope_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Scope: Playlist Context Menu")
            .next()
            .is_some()
    })
    .await;
    assert!(playlist_menu_scope_found);

    assert_eq!(details_state.get_item().network_permissions.row_count(), 2);
    assert_eq!(
        details_state.get_item().filesystem_permissions.row_count(),
        2
    );
    assert_eq!(details_state.get_item().scopes.row_count(), 9);

    let ext_handler = state_manager.get_extension_handler();
    assert!(ext_handler.get_extension("app.moosync.sample").is_ok());

    close_handles[0]
        .single_click(slint::platform::PointerEventButton::Left)
        .await;

    let modal_closed = wait_until(|| {
        !main_window
            .global::<ExtensionDetailsState>()
            .get_show_modal()
    })
    .await;
    assert!(modal_closed);

    let unmounted = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Close Extension Details")
            .next()
            .is_none()
    })
    .await;
    assert!(unmounted);
    let close_handles_after: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Close Extension Details").collect();
    assert_eq!(close_handles_after.len(), 0);

    assert!(
        !main_window
            .global::<ExtensionDetailsState>()
            .get_show_modal()
    );

    main_window
        .global::<SettingsState>()
        .set_show_settings(false);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(false);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Paths);
    tokio::time::sleep(Duration::from_millis(100)).await;
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_extension_install_prompt_lifecycle(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(false);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(false);
    tokio::time::sleep(Duration::from_millis(50)).await;

    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::Extensions);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Extensions);

    let msxt_path = get_sample_msxt_path();
    assert!(
        msxt_path.exists(),
        "Sample msxt does not exist at {:?}",
        msxt_path
    );

    // Trigger local extension install inspection
    main_window
        .global::<AppCallbacks>()
        .invoke_install_extension(msxt_path.to_str().unwrap().into());

    let modal_opened = wait_until(|| {
        main_window
            .global::<ExtensionDetailsState>()
            .get_show_modal()
    })
    .await;
    assert!(modal_opened);

    let details_state = main_window.global::<ExtensionDetailsState>();
    assert!(details_state.get_show_install_prompt());
    assert!(details_state.get_item().is_unsigned);
    assert_eq!(details_state.get_item().name, "Sample Extension (Rust)");
    assert_eq!(details_state.get_item().network_permissions.row_count(), 2);
    assert_eq!(
        details_state
            .get_item()
            .network_permissions
            .row_data(0)
            .unwrap()
            .justification,
        "Access remote media streams and synchronize playlists"
    );
    assert_eq!(
        details_state.get_item().filesystem_permissions.row_count(),
        2
    );
    assert_eq!(
        details_state
            .get_item()
            .filesystem_permissions
            .row_data(0)
            .unwrap()
            .justification,
        "Access local music files and cache sandbox storage"
    );
    assert_eq!(details_state.get_item().scopes.row_count(), 5);
    assert_eq!(
        details_state
            .get_item()
            .scopes
            .row_data(0)
            .unwrap()
            .justification,
        "Core playback, search, and context menu integration"
    );

    // Verify Reject & Approve action buttons are accessible
    let reject_btn_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Reject Extension Installation")
            .next()
            .is_some()
    })
    .await;
    assert!(reject_btn_found);

    let approve_btn_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Approve Extension Installation")
            .next()
            .is_some()
    })
    .await;
    assert!(approve_btn_found);

    // Reject installation
    details_state.invoke_reject();

    let modal_closed = wait_until(|| {
        !main_window
            .global::<ExtensionDetailsState>()
            .get_show_modal()
    })
    .await;
    assert!(modal_closed);

    // Trigger install again and approve
    main_window
        .global::<AppCallbacks>()
        .invoke_install_extension(msxt_path.to_str().unwrap().into());

    let modal_opened_again = wait_until(|| {
        main_window
            .global::<ExtensionDetailsState>()
            .get_show_modal()
    })
    .await;
    assert!(modal_opened_again);

    details_state.invoke_approve();

    let modal_closed_after_approve = wait_until(|| {
        !main_window
            .global::<ExtensionDetailsState>()
            .get_show_modal()
    })
    .await;
    assert!(modal_closed_after_approve);

    let ext_handler = state_manager.get_extension_handler();
    let ext_installed = wait_until(|| {
        ext_handler
            .get_active_extensions()
            .iter()
            .any(|e| e.get_package_name() == "app.moosync.sample")
    })
    .await;
    assert!(ext_installed);

    main_window
        .global::<SettingsState>()
        .set_show_settings(false);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(false);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_extension_get_lyrics(_main_window: MainWindow, state_manager: StateManager) {
    let _ext = ExtensionFixture::new(&state_manager).await;

    let test_song = create_test_song(
        "lyric_ext_song",
        "Sample Song",
        "Sample Album",
        "Sample Artist",
    );

    let lyrics = slint_app::utils::fetch_song_lyrics(&state_manager, &test_song).await;

    assert!(lyrics.is_some());
    let lyrics_val = lyrics.unwrap();
    assert!(lyrics_val.is_synced);
    assert_eq!(lyrics_val.lines.len(), 100);
    assert_eq!(lyrics_val.lines[0].text, "Sample lyric line 1");
    assert_eq!(lyrics_val.lines[0].time_ms, 0);
    assert_eq!(lyrics_val.lines[1].text, "Sample lyric line 2");
    assert_eq!(lyrics_val.lines[1].time_ms, 500);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_extension_song_context_menu(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let song = create_test_song(
        "ctx_target_song",
        "Context Target Song",
        "Context Album",
        "Context Artist",
    );
    database.insert_songs(vec![song]).await.unwrap();

    let _ext = ExtensionFixture::new(&state_manager).await;

    if main_window.global::<AppProps>().get_active_page() == Pages::AllSongs {
        main_window
            .global::<AppCallbacks>()
            .invoke_active_page_changed(Pages::Explore);
        let _ = wait_until(|| main_window.global::<AppProps>().get_active_page() == Pages::Explore)
            .await;
    }

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AllSongs);

    let songs_loaded = wait_until(|| {
        main_window
            .global::<AllSongsPageProps>()
            .get_songs()
            .row_count()
            > 0
    })
    .await;
    assert!(songs_loaded);

    let song_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Context Target Song").count() > 0
    })
    .await;
    assert!(song_found);

    let song_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Context Target Song").collect();
    assert_eq!(song_handles.len(), 1);
    assert!(song_handles[0].is_valid());

    song_handles[0]
        .single_click(slint::platform::PointerEventButton::Right)
        .await;

    let action_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Sample Song Action").count() > 0
    })
    .await;
    assert!(action_found);

    let action_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Sample Song Action").collect();
    assert_eq!(action_handles.len(), 1);
    assert!(action_handles[0].is_valid());

    action_handles[0].invoke_accessible_default_action();

    let action_executed = wait_until_async(|| async {
        database
            .get_songs_by_options(GetSongOptions {
                song: Some(SearchableSong {
                    id: Some("app.moosync.sample:ctx_action_song".into()),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .await
            .is_ok_and(|songs| {
                songs.len() == 1
                    && songs[0].song.as_ref().and_then(|s| s.title.as_deref())
                        == Some("Context Action Song")
            })
    })
    .await;
    assert!(action_executed);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_extension_playlist_context_menu(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let playlist = Playlist {
        playlist_id: Some("ctx_target_playlist".into()),
        playlist_name: "Context Target Playlist".into(),
        ..Default::default()
    };
    database.create_playlist(playlist).await.unwrap();

    let _ext = ExtensionFixture::new(&state_manager).await;

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Playlists);

    let playlists_loaded = wait_until(|| {
        main_window
            .global::<PlaylistsPageProps>()
            .get_playlists()
            .row_count()
            > 0
    })
    .await;
    assert!(playlists_loaded);

    let playlist_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Context Target Playlist").count() > 0
    })
    .await;
    assert!(playlist_found);

    let playlist_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Context Target Playlist").collect();
    assert_eq!(playlist_handles.len(), 1);
    assert!(playlist_handles[0].is_valid());

    playlist_handles[0]
        .single_click(slint::platform::PointerEventButton::Right)
        .await;

    let action_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Sample Playlist Action").count() > 0
    })
    .await;
    assert!(action_found);

    let action_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Sample Playlist Action").collect();
    assert_eq!(action_handles.len(), 1);
    assert!(action_handles[0].is_valid());

    action_handles[0].invoke_accessible_default_action();

    let action_executed = wait_until_async(|| async {
        database
            .get_playlists(
                Playlist {
                    playlist_id: Some("app.moosync.sample:ctx_action_playlist".into()),
                    ..Default::default()
                },
                false,
            )
            .await
            .is_ok_and(|playlists| {
                playlists.len() == 1 && playlists[0].playlist_name == "Context Action Playlist"
            })
    })
    .await;
    assert!(action_executed);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_multiple_unsigned_extensions_sequential_approval(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::Extensions);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Extensions);

    let msxt_path = get_sample_msxt_path();
    assert!(msxt_path.exists());

    main_window
        .global::<AppCallbacks>()
        .invoke_install_extension(msxt_path.to_str().unwrap().into());

    let first_opened = wait_until(|| {
        main_window
            .global::<ExtensionDetailsState>()
            .get_show_modal()
    })
    .await;
    assert!(first_opened);

    // Enqueue a second install prompt while the first modal is open.
    main_window
        .global::<AppCallbacks>()
        .invoke_install_extension(msxt_path.to_str().unwrap().into());
    tokio::time::sleep(Duration::from_millis(200)).await;

    let approve_ready = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Approve Extension Installation")
            .next()
            .is_some()
    })
    .await;
    assert!(approve_ready);

    let approve_btn =
        ElementHandle::find_by_accessible_label(&main_window, "Approve Extension Installation")
            .next()
            .unwrap();
    approve_btn.invoke_accessible_default_action();
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert!(
        main_window
            .global::<ExtensionDetailsState>()
            .get_show_modal(),
        "Second queued extension prompt should remain open after approving the first"
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_new_lyrics_extension_triggers_fetch(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let test_song = create_test_song(
        "ext_lyrics_trigger_song",
        "Sample Song",
        "Sample Album",
        "Sample Artist",
    );
    {
        let player_handler = state_manager.get_player_handler();
        player_handler.add_to_queue(vec![test_song]).await;
        player_handler.play_index(0).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let _empty_ext = ExtensionFixture::new_empty(&state_manager).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!main_window.global::<QueuePageProps>().get_has_lyrics());

    let _lyrics_ext = ExtensionFixture::new(&state_manager).await;
    let fetched = wait_until(|| main_window.global::<QueuePageProps>().get_has_lyrics()).await;

    assert!(fetched);
    let props = main_window.global::<QueuePageProps>();
    assert!(props.get_has_lyrics());
    assert_eq!(props.get_lyrics_lines().row_count(), 100);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_extension_settings_status_group_no_overflow(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    main_window
        .window()
        .set_size(slint::LogicalSize::new(1000.0, 1080.0));
    main_window
        .global::<ExtensionsPreferenceProps>()
        .set_static_preferences(ModelRc::default());
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::Extensions);
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);

    let page_ready = wait_until(|| {
        main_window
            .global::<ExtensionsPreferenceProps>()
            .get_static_preferences()
            .row_count()
            > 0
    })
    .await;
    assert!(page_ready);

    let long_sentence =
        "Soloist pairing failed because binary hash verification did not match the expected manifest value. "
            .repeat(3);
    let long_token = format!(
        "https://github.com/Moosync/moosync-exts/actions/workflows/update_spotify_hashes.yaml?sha256={}",
        "a".repeat(96)
    );

    let group = ExtensionPreferenceGroup {
        package_name: "app.moosync.spotify".into(),
        display_name: "Spotify".into(),
        preferences: ModelRc::new(VecModel::from(vec![PreferenceItem {
            id: "soloist_status".into(),
            pref_type: PreferenceType::StatusGroup,
            title: "Soloist Status".into(),
            subtitle: "Current state of the Spotify Soloist playback daemon".into(),
            status_dots: ModelRc::new(VecModel::from(vec![
                StatusDotItem {
                    title: "Error".into(),
                    subtitle: long_sentence.clone().into(),
                    color: StatusDotColor::Error,
                },
                StatusDotItem {
                    title: "Mismatch".into(),
                    subtitle: long_token.clone().into(),
                    color: StatusDotColor::Warn,
                },
            ])),
            ..Default::default()
        }])),
    };

    main_window
        .global::<ExtensionsPreferenceProps>()
        .set_extension_preferences(ModelRc::new(VecModel::from(vec![group])));
    tokio::time::sleep(Duration::from_millis(50)).await;

    main_window
        .window()
        .dispatch_event(slint::platform::WindowEvent::PointerScrolled {
            position: slint::LogicalPosition::new(500.0, 540.0),
            delta_x: 0.0,
            delta_y: -400.0,
        });
    tokio::time::sleep(Duration::from_millis(50)).await;

    let win_size = main_window.window().size();
    let scale = main_window.window().scale_factor();
    let win_logical_w = win_size.width as f32 / scale;
    let status_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Soloist Status").collect();
    let sentence_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, &long_sentence).collect();
    let token_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, &long_token).collect();

    assert_eq!(status_handles.len(), 1);
    assert_eq!(sentence_handles.len(), 1);
    assert_eq!(token_handles.len(), 1);

    let status_right = status_handles[0].absolute_position().x + status_handles[0].size().width;
    let sentence_size = sentence_handles[0].size();
    let token_size = token_handles[0].size();
    assert!(sentence_size.width > 0.0);
    assert!(token_size.width > 0.0);

    let sentence_right = sentence_handles[0].absolute_position().x + sentence_size.width;
    let token_right = token_handles[0].absolute_position().x + token_size.width;
    assert!(
        sentence_right <= status_right + 1.0 && sentence_right <= win_logical_w,
        "Long status sentence overflows StatusGroup or window (right={sentence_right}, status_right={status_right}, win_logical_w={win_logical_w})"
    );
    assert!(
        token_right <= status_right + 1.0 && token_right <= win_logical_w,
        "Long unbreakable status token overflows StatusGroup or window (right={token_right}, status_right={status_right}, win_logical_w={win_logical_w})"
    );

    let initial_x = token_handles[0].absolute_position().x;
    let center_y = token_handles[0].absolute_position().y + token_size.height / 2.0;
    let drag_start = slint::LogicalPosition::new(status_right - 20.0, center_y);
    let drag_end =
        slint::LogicalPosition::new(status_handles[0].absolute_position().x + 20.0, center_y);
    main_window
        .window()
        .dispatch_event(slint::platform::WindowEvent::PointerPressed {
            position: drag_start,
            button: slint::platform::PointerEventButton::Left,
        });
    main_window
        .window()
        .dispatch_event(slint::platform::WindowEvent::PointerMoved { position: drag_end });
    main_window
        .window()
        .dispatch_event(slint::platform::WindowEvent::PointerReleased {
            position: drag_end,
            button: slint::platform::PointerEventButton::Left,
        });
    main_window
        .window()
        .dispatch_event(slint::platform::WindowEvent::PointerScrolled {
            position: slint::LogicalPosition::new(win_logical_w / 2.0, center_y),
            delta_x: -200.0,
            delta_y: 0.0,
        });
    tokio::time::sleep(Duration::from_millis(50)).await;

    let after_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, &long_token).collect();
    assert_eq!(after_handles.len(), 1);
    assert!(
        (after_handles[0].absolute_position().x - initial_x).abs() < 1.0,
        "Settings screen must not scroll horizontally (before_x={initial_x}, after_x={})",
        after_handles[0].absolute_position().x
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_extension_registries_refresh_button_shows_spinner_and_disables(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(300))
                .set_body_bytes(Vec::<u8>::new()),
        )
        .mount(&server)
        .await;
    let registry_url = format!("{}/manifest.pb", server.uri());
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::Extensions);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Extensions);
    let loaded = wait_until(|| {
        main_window
            .global::<ExtensionsPreferenceProps>()
            .get_static_preferences()
            .row_count()
            == 1
    })
    .await;
    assert!(loaded);
    main_window
        .global::<AppCallbacks>()
        .invoke_preference_changed(PreferenceChange {
            id: "extension_registries".into(),
            value_string: registry_url.clone().into(),
            value_bool: false,
            value_number: 0.0,
            value_list: ModelRc::default(),
        });
    let config = state_manager.get_preference_config();
    let registry_saved = wait_until(|| {
        config
            .load(&EXTENSION_REGISTRIES)
            .value::<Vec<String>>()
            .is_some_and(|urls| urls.contains(&registry_url))
    })
    .await;
    assert!(registry_saved);
    let ready = wait_until(|| {
        !state_manager
            .get_extension_handler()
            .is_fetching_remote_manifests()
            && !main_window
                .global::<ExtensionsPageProps>()
                .get_is_refreshing_registries()
            && ElementHandle::find_by_accessible_label(&main_window, "Refresh").count() == 1
    })
    .await;
    assert!(ready);
    let requests_before = server.received_requests().await.unwrap().len();

    let refresh_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Refresh").collect();
    assert_eq!(refresh_handles.len(), 1);
    refresh_handles[0]
        .single_click(slint::platform::PointerEventButton::Left)
        .await;
    let spinning = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Refreshing extension registries")
            .count()
            == 1
    })
    .await;
    let prop_during = main_window
        .global::<ExtensionsPageProps>()
        .get_is_refreshing_registries();
    let core_during = state_manager
        .get_extension_handler()
        .is_fetching_remote_manifests();
    let refresh_count_during =
        ElementHandle::find_by_accessible_label(&main_window, "Refresh").count();
    let spinner_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Refreshing extension registries")
            .collect();
    assert_eq!(spinner_handles.len(), 1);
    spinner_handles[0]
        .single_click(slint::platform::PointerEventButton::Left)
        .await;
    let finished = wait_until(|| {
        !state_manager
            .get_extension_handler()
            .is_fetching_remote_manifests()
            && !main_window
                .global::<ExtensionsPageProps>()
                .get_is_refreshing_registries()
            && ElementHandle::find_by_accessible_label(&main_window, "Refresh").count() == 1
    })
    .await;
    let requests_after = server.received_requests().await.unwrap().len();

    assert!(spinning);
    assert!(prop_during);
    assert!(core_during);
    assert_eq!(refresh_count_during, 0);
    assert!(finished);
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Refreshing extension registries")
            .count(),
        0
    );
    assert_eq!(requests_after - requests_before, 1);
}

integration_test!(
    test_playlists_extension_integration => do_playlists_extension_integration,
    test_extension_content_toggle_provider_off => do_extension_content_toggle_provider_off,
    test_extension_content_toggle_provider_on => do_extension_content_toggle_provider_on,
    test_artist_content_extension_toggle_and_open => do_artist_content_extension_toggle_and_open,
    test_album_content_extension_toggle_and_open => do_album_content_extension_toggle_and_open,
    test_extension_content_pagination_load_more => do_extension_content_pagination_load_more,
    test_multiple_extensions_pagination_integration => do_multiple_extensions_pagination_integration,
    // test_extension_preference_text_input => do_extension_preference_text_input,
    // test_extension_preference_toggle => do_extension_preference_toggle,
    test_extension_details_modal_lifecycle => do_extension_details_modal_lifecycle,
    test_extension_install_prompt_lifecycle => do_extension_install_prompt_lifecycle,
    test_extension_get_lyrics => do_extension_get_lyrics,
    test_new_lyrics_extension_triggers_fetch => do_new_lyrics_extension_triggers_fetch,
    test_extension_song_context_menu => do_extension_song_context_menu,
    test_extension_playlist_context_menu => do_extension_playlist_context_menu,
    test_multiple_unsigned_extensions_sequential_approval => do_multiple_unsigned_extensions_sequential_approval,
    test_extension_settings_status_group_no_overflow => do_extension_settings_status_group_no_overflow,
    test_extension_registries_refresh_button_shows_spinner_and_disables => do_extension_registries_refresh_button_shows_spinner_and_disables,
);
