use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

use database::PlaybackSessionRecord;
use i_slint_backend_testing::ElementHandle;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use slint_app::{
    AlbumContentPageProps, AlbumModel, AlbumsPageProps, AllSongsPageProps, AppCallbacks, AppProps,
    ArtistContentPageProps, ArtistModel, ArtistsPageProps, ContextMenuCallbacks, ExplorePageProps,
    ExtensionProviderItem, MainWindow, Pages, PlaylistContentPageProps, PlaylistModel,
    PlaylistsPageProps, SavePlaylistState, SongModel, UtilCallbacks,
    test_utils::integration::{click_element, create_test_song, integration_test, wait_until},
};
use songs_proto::moosync::types::{
    AnalyticsQueryOptions, Artist, InnerSong, PlaybackSource, Playlist, Song,
};
use state_manager::StateManager;
use tempdir::TempDir;

#[tracing::instrument(level = "debug", skip_all)]
async fn do_view_all_songs(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let song = create_test_song("s1", "Song Alpha", "Album Alpha", "Artist Alpha");
    database.insert_songs(vec![song]).await.unwrap();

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

    let updated = wait_until(|| {
        let songs = main_window.global::<AllSongsPageProps>().get_songs();
        songs.row_count() > 0
            && songs
                .row_data(0)
                .is_some_and(|s| s.title == "Song Alpha" && s.id == "s1")
    })
    .await;
    assert!(updated);

    let found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Song Alpha").count() > 0
    })
    .await;
    assert!(found);

    let song_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Song Alpha").collect();
    assert_eq!(song_handles.len(), 1);
    assert!(song_handles[0].is_valid());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_view_playlists(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let playlist = Playlist {
        playlist_id: Some("pl1".into()),
        playlist_name: "Favorites Playlist".into(),
        ..Default::default()
    };
    database.create_playlist(playlist).await.unwrap();

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Playlists);

    let updated = wait_until(|| {
        let playlists = main_window.global::<PlaylistsPageProps>().get_playlists();
        playlists.row_count() > 0
            && playlists
                .row_data(0)
                .is_some_and(|p| p.title == "Favorites Playlist" && p.id == "pl1")
    })
    .await;
    assert!(updated);

    let found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Favorites Playlist").count() > 0
    })
    .await;
    assert!(found);

    let handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Favorites Playlist").collect();
    assert_eq!(handles.len(), 1);
    assert!(handles[0].is_valid());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_view_playlist_content(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let song = create_test_song("s1", "Content Song", "Content Album", "Content Artist");
    database.insert_songs(vec![song.clone()]).await.unwrap();
    let playlist = Playlist {
        playlist_id: Some("pl2".into()),
        playlist_name: "Greatest Hits".into(),
        ..Default::default()
    };
    database
        .create_playlist_with_songs(playlist, &[song])
        .await
        .unwrap();

    main_window
        .global::<PlaylistsPageProps>()
        .set_selected_playlist(PlaylistModel {
            id: "pl2".into(),
            title: "Greatest Hits".into(),
            ..Default::default()
        });

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::PlaylistContent);

    let updated = wait_until(|| {
        let songs = main_window.global::<PlaylistContentPageProps>().get_songs();
        songs.row_count() > 0
            && songs
                .row_data(0)
                .is_some_and(|s| s.title == "Content Song" && s.id == "s1")
    })
    .await;
    assert!(updated);

    let found_song = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Content Song").count() > 0
    })
    .await;
    assert!(found_song);

    let handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Content Song").collect();
    assert_eq!(handles.len(), 1);
    assert!(handles[0].is_valid());

    let found_header = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Greatest Hits").count() > 0
    })
    .await;
    assert!(found_header);

    let header_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Greatest Hits").collect();
    assert_eq!(header_handles.len(), 1);
    assert!(header_handles[0].is_valid());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_view_albums(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let song = create_test_song("s2", "Rock Song", "Rock Album", "Rock Artist");
    database.insert_songs(vec![song]).await.unwrap();

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Albums);

    let updated = wait_until(|| {
        let albums = main_window.global::<AlbumsPageProps>().get_albums();
        albums.row_count() > 0 && albums.row_data(0).is_some_and(|a| a.title == "Rock Album")
    })
    .await;
    assert!(updated);

    let found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Rock Album").count() > 0
    })
    .await;
    assert!(found);

    let handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Rock Album").collect();
    assert_eq!(handles.len(), 1);
    assert!(handles[0].is_valid());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_view_album_content(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let song = create_test_song("s2", "Album Song", "Rock Album", "Rock Artist");
    let inserted = database.insert_songs(vec![song]).await.unwrap();
    let album_id = inserted[0]
        .album
        .as_ref()
        .unwrap()
        .album_id
        .clone()
        .unwrap_or_default();

    main_window
        .global::<AlbumsPageProps>()
        .set_selected_album(AlbumModel {
            id: album_id.into(),
            title: "Rock Album".into(),
            ..Default::default()
        });

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::AlbumContent);

    let updated = wait_until(|| {
        let songs = main_window.global::<AlbumContentPageProps>().get_songs();
        songs.row_count() > 0
            && songs
                .row_data(0)
                .is_some_and(|s| s.title == "Album Song" && s.id == "s2")
    })
    .await;
    assert!(updated);

    let found_song = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Album Song").count() > 0
    })
    .await;
    assert!(found_song);

    let handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Album Song").collect();
    assert_eq!(handles.len(), 1);
    assert!(handles[0].is_valid());

    let found_header = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Rock Album").count() > 0
    })
    .await;
    assert!(found_header);

    let header_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Rock Album").collect();
    assert_eq!(header_handles.len(), 1);
    assert!(header_handles[0].is_valid());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_view_artists(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let song = create_test_song("s3", "Pop Song", "Pop Album", "Rock Star");
    database.insert_songs(vec![song]).await.unwrap();

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Artists);

    let updated = wait_until(|| {
        let artists = main_window.global::<ArtistsPageProps>().get_artists();
        artists.row_count() > 0 && artists.row_data(0).is_some_and(|a| a.title == "Rock Star")
    })
    .await;
    assert!(updated);

    let found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Rock Star").count() > 0
    })
    .await;
    assert!(found);

    let handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Rock Star").collect();
    assert_eq!(handles.len(), 1);
    assert!(handles[0].is_valid());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_view_artist_content(main_window: MainWindow, state_manager: StateManager) {
    let database = state_manager.get_database();
    let song = create_test_song("s3", "Artist Song", "Pop Album", "Rock Star");
    let inserted = database.insert_songs(vec![song]).await.unwrap();
    let artist_id = inserted[0].artists[0].artist_id.clone().unwrap_or_default();

    main_window
        .global::<ArtistsPageProps>()
        .set_selected_artist(ArtistModel {
            id: artist_id.into(),
            title: "Rock Star".into(),
            ..Default::default()
        });

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::ArtistContent);

    let updated = wait_until(|| {
        let songs = main_window.global::<ArtistContentPageProps>().get_songs();
        songs.row_count() > 0
            && songs
                .row_data(0)
                .is_some_and(|s| s.title == "Artist Song" && s.id == "s3")
    })
    .await;
    assert!(updated);

    let found_song = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Artist Song").count() > 0
    })
    .await;
    assert!(found_song);

    let handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Artist Song").collect();
    assert_eq!(handles.len(), 1);
    assert!(handles[0].is_valid());

    let found_header = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Rock Star").count() > 0
    })
    .await;
    assert!(found_header);

    let header_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Rock Star").collect();
    assert_eq!(header_handles.len(), 1);
    assert!(header_handles[0].is_valid());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_select_single_song(main_window: MainWindow, _state_manager: StateManager) {
    let current_selected = ModelRc::new(VecModel::default());
    let new_selected = main_window
        .global::<UtilCallbacks>()
        .invoke_update_selection(current_selected, 2, 0, false, false, false, 5);

    assert_eq!(new_selected.row_count(), 1);
    assert_eq!(new_selected.row_data(0), Some(2));
    assert!(
        main_window
            .global::<UtilCallbacks>()
            .invoke_is_index_selected(new_selected, 2)
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_select_multiple_songs_ctrl(main_window: MainWindow, _state_manager: StateManager) {
    let current_selected = ModelRc::new(VecModel::from(vec![1, 3]));
    let new_selected = main_window
        .global::<UtilCallbacks>()
        .invoke_update_selection(current_selected, 2, 0, true, false, false, 5);

    assert_eq!(new_selected.row_count(), 3);
    assert!(
        main_window
            .global::<UtilCallbacks>()
            .invoke_is_index_selected(new_selected.clone(), 1)
    );
    assert!(
        main_window
            .global::<UtilCallbacks>()
            .invoke_is_index_selected(new_selected.clone(), 2)
    );
    assert!(
        main_window
            .global::<UtilCallbacks>()
            .invoke_is_index_selected(new_selected, 3)
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_select_range_songs_shift(main_window: MainWindow, _state_manager: StateManager) {
    let current_selected = ModelRc::new(VecModel::from(vec![1]));
    let new_selected = main_window
        .global::<UtilCallbacks>()
        .invoke_update_selection(current_selected, 3, 1, false, true, false, 5);

    assert_eq!(new_selected.row_count(), 3);
    assert!(
        main_window
            .global::<UtilCallbacks>()
            .invoke_is_index_selected(new_selected.clone(), 1)
    );
    assert!(
        main_window
            .global::<UtilCallbacks>()
            .invoke_is_index_selected(new_selected.clone(), 2)
    );
    assert!(
        main_window
            .global::<UtilCallbacks>()
            .invoke_is_index_selected(new_selected, 3)
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_get_selected_songs(main_window: MainWindow, _state_manager: StateManager) {
    let s0 = create_test_song("s0", "Song 0", "Album 0", "Artist 0");
    let s1 = create_test_song("s1", "Song 1", "Album 1", "Artist 1");
    let s2 = create_test_song("s2", "Song 2", "Album 2", "Artist 2");

    let songs_model = ModelRc::new(VecModel::from(vec![
        SongModel::from(s0),
        SongModel::from(s1.clone()),
        SongModel::from(s2.clone()),
    ]));
    let selected_indices = ModelRc::new(VecModel::from(vec![1, 2]));

    let selected_songs = main_window
        .global::<UtilCallbacks>()
        .invoke_get_selected_songs(songs_model, selected_indices);

    assert_eq!(selected_songs.row_count(), 2);
    assert_eq!(selected_songs.row_data(0).map(|s| s.id), Some("s1".into()));
    assert_eq!(selected_songs.row_data(1).map(|s| s.id), Some("s2".into()));
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_has_active_extension_providers(main_window: MainWindow, _state_manager: StateManager) {
    let empty_providers = ModelRc::new(VecModel::default());
    assert!(
        !main_window
            .global::<UtilCallbacks>()
            .invoke_has_active_extension_providers(empty_providers)
    );

    let active_providers = ModelRc::new(VecModel::from(vec![ExtensionProviderItem {
        id: "p1".into(),
        name: "Provider 1".into(),
        enabled: true,
    }]));
    assert!(
        main_window
            .global::<UtilCallbacks>()
            .invoke_has_active_extension_providers(active_providers)
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_context_menu_add_to_playlist_new(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let song = create_test_song("s_new_pl", "Song New PL", "Album Alpha", "Artist Alpha");
    let song_model = SongModel::from(song);
    let song_models = ModelRc::new(VecModel::from(vec![song_model]));

    let callbacks = main_window.global::<ContextMenuCallbacks>();
    let items = callbacks.invoke_get_song_menu_items(song_models.clone());
    assert!(items.row_count() > 0);

    callbacks.invoke_song_action(song_models, "add_to_playlist:__new__".into());

    let opened = wait_until(|| main_window.global::<SavePlaylistState>().get_show_modal()).await;
    assert!(opened);
    assert_eq!(
        main_window
            .global::<SavePlaylistState>()
            .get_songs()
            .row_count(),
        1
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_explore_rediscover_and_not_interested(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let temp_dir = TempDir::new("explore_rediscover_e2e").unwrap();
    let audio_path = temp_dir.path().join("rediscover_track.mp3");
    fs::write(&audio_path, b"audio").unwrap();
    let song = Song {
        song: Some(InnerSong {
            id: Some("rediscover_e2e_1".to_string()),
            title: Some("Rediscover Anthem".to_string()),
            path: Some(audio_path.to_string_lossy().into_owned()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Classic Artist".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let stale_ts = now - 20 * 86_400;
    let database = state_manager.get_database();
    database
        .record_playback_session(PlaybackSessionRecord {
            song: &song,
            started_at: stale_ts,
            listened_seconds: 180.0,
            completed: true,
            skipped: false,
            source: PlaybackSource::Manual,
            session_id: Some(1),
            replayed: false,
        })
        .await
        .unwrap();

    main_window
        .global::<AppCallbacks>()
        .invoke_active_page_changed(Pages::Explore);

    let loaded = wait_until(|| {
        let props = main_window.global::<ExplorePageProps>();
        !props.get_is_loading()
            && props.get_active_songs().row_count() == 1
            && props.get_selected_provider_key() == "builtin:rediscover"
    })
    .await;
    assert!(loaded);

    let chip_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Rediscover").count() == 1
    })
    .await;
    assert!(chip_found);
    let track_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Rediscover Anthem").count() == 1
    })
    .await;
    assert!(track_found);

    let refresh_buttons: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Refresh").collect();
    assert_eq!(refresh_buttons.len(), 1);
    click_element(&refresh_buttons[0]).await;
    let reloaded = wait_until(|| {
        let props = main_window.global::<ExplorePageProps>();
        !props.get_is_loading() && props.get_active_songs().row_count() == 1
    })
    .await;
    assert!(reloaded);

    let song_models = ModelRc::new(VecModel::from(vec![SongModel::from(song)]));
    let callbacks = main_window.global::<ContextMenuCallbacks>();
    let menu_items = callbacks.invoke_get_song_menu_items(song_models.clone());
    let has_not_interested = (0..menu_items.row_count()).any(|i| {
        menu_items
            .row_data(i)
            .is_some_and(|item| item.action_id == "not_interested")
    });
    assert!(has_not_interested);

    callbacks.invoke_song_action(song_models, "not_interested".into());

    let cleared = wait_until(|| {
        main_window
            .global::<ExplorePageProps>()
            .get_active_songs()
            .row_count()
            == 0
    })
    .await;
    assert!(cleared);
    let track_unmounted = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Rediscover Anthem").count() == 0
    })
    .await;
    assert!(track_unmounted);

    let analytics = database
        .get_song_analytics(AnalyticsQueryOptions::default())
        .await
        .unwrap();
    let entry = analytics
        .songs
        .iter()
        .find(|item| item.song_id == "rediscover_e2e_1");
    assert_eq!(entry.map(|item| item.feedback), Some(-1));
}

integration_test!(
    test_view_all_songs => do_view_all_songs,
    test_view_playlists => do_view_playlists,
    test_view_playlist_content => do_view_playlist_content,
    test_view_albums => do_view_albums,
    test_view_album_content => do_view_album_content,
    test_view_artists => do_view_artists,
    test_view_artist_content => do_view_artist_content,
    test_select_single_song => do_select_single_song,
    test_select_multiple_songs_ctrl => do_select_multiple_songs_ctrl,
    test_select_range_songs_shift => do_select_range_songs_shift,
    test_get_selected_songs => do_get_selected_songs,
    test_has_active_extension_providers => do_has_active_extension_providers,
    test_context_menu_add_to_playlist_new => do_context_menu_add_to_playlist_new,
    test_explore_rediscover_and_not_interested => do_explore_rediscover_and_not_interested,
);
