use rstest::rstest;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use songs_proto::moosync::types::{
    GetSongOptions, InnerSong, PlaybackSource, Playlist, SearchableSong, Song, SongType,
};
use tracing_test::traced_test;

use super::{
    ACTION_ADD_TO_LIBRARY, ACTION_ADD_TO_PLAYLIST_NEW, ACTION_ADD_TO_QUEUE,
    ACTION_CLEAR_QUEUE_AND_PLAY, ACTION_PLAY_NEXT, ACTION_PLAY_NOW, ACTION_REMOVE_FROM_PLAYLIST,
    PREFIX_ADD_TO_PLAYLIST, PREFIX_EXTENSION, PREFIX_GOTO_ALBUM, PREFIX_GOTO_ARTIST,
    PREFIX_TOGGLE_EXTENSION, build_album_context_menu_items, build_artist_context_menu_items,
    build_genre_context_menu_items, build_playlist_context_menu_items,
    build_queue_context_menu_items, build_song_context_menu_items, dispatch_album_context_action,
    dispatch_artist_context_action, dispatch_genre_context_action,
    handle_extension_context_action, handle_toggle_extension_context_action,
};
use crate::{
    AlbumContentPageProps, AlbumModel, AppCallbacks, AppProps, ArtistContentPageProps, ArtistModel,
    ContextMenuItem, ExtensionProviderItem, GenreModel, MainWindow, Pages,
    PlaylistContentPageProps, PlaylistModel, PlaylistsPageProps, SongModel,
    test_utils::{TestSlintSmContext, main_window, state_manager_fixture},
};

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_build_song_context_menu_items(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let state_manager = sm;
    let song_models = ModelRc::default();

    let items = build_song_context_menu_items(&main_window, state_manager.clone(), &song_models);

    assert_eq!(items.row_count(), 5);
    for i in 0..items.row_count() {
        let item = items.row_data(i).unwrap();
        assert!(item.icon.size().width > 0);
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_build_queue_context_menu_items(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let state_manager = sm;
    let song_models = ModelRc::default();

    let items =
        build_queue_context_menu_items(&main_window, state_manager.clone(), &song_models, 0, false);
    let autoplay_items =
        build_queue_context_menu_items(&main_window, state_manager, &song_models, 0, true);

    assert_eq!(items.row_count(), 3);
    assert_eq!(autoplay_items.row_count(), 4);
    assert_eq!(
        autoplay_items.row_data(3).unwrap().action_id.as_str(),
        "not_interested"
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_build_song_context_menu_items_with_album_and_artists(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let state_manager = sm;

    let artist = crate::ArtistModel {
        id: "artist_1".into(),
        title: "Great Artist".into(),
        ..Default::default()
    };
    let song = crate::SongModel {
        id: "song_1".into(),
        title: "Song 1".into(),
        album_name: "Great Album".into(),
        artists: ModelRc::new(slint::VecModel::from(vec![artist])),
        ..Default::default()
    };
    let song_models = ModelRc::new(slint::VecModel::from(vec![song]));

    let items = build_song_context_menu_items(&main_window, state_manager.clone(), &song_models);

    assert!(items.row_count() >= 5);
    for i in 0..items.row_count() {
        let item = items.row_data(i).unwrap();
        assert!(item.icon.size().width > 0);
        for j in 0..item.sub_items.row_count() {
            let sub = item.sub_items.row_data(j).unwrap();
            assert!(sub.icon.size().width > 0);
        }
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_dispatch_song_context_action_playback(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let state_manager = sm;

    let song = crate::SongModel {
        id: "song_1".into(),
        title: "Song 1".into(),
        ..Default::default()
    };
    let song_models = ModelRc::new(slint::VecModel::from(vec![song]));
    let weak = main_window.as_weak();

    super::dispatch_song_context_action(&weak, &state_manager, &song_models, ACTION_PLAY_NOW);
    super::dispatch_song_context_action(&weak, &state_manager, &song_models, ACTION_PLAY_NEXT);
    super::dispatch_song_context_action(
        &weak,
        &state_manager,
        &song_models,
        ACTION_CLEAR_QUEUE_AND_PLAY,
    );
    super::dispatch_song_context_action(&weak, &state_manager, &song_models, ACTION_ADD_TO_QUEUE);

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let queue = state_manager.get_player_handler().player_data.get_queue();
    assert!(!queue.is_empty());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_dispatch_song_context_action_playlist_and_nav(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let state_manager = sm;

    let song = crate::SongModel {
        id: "song_1".into(),
        title: "Song 1".into(),
        ..Default::default()
    };
    let song_models = ModelRc::new(slint::VecModel::from(vec![song]));
    let weak = main_window.as_weak();

    super::dispatch_song_context_action(
        &weak,
        &state_manager,
        &song_models,
        &format!("{PREFIX_ADD_TO_PLAYLIST}p_test"),
    );
    super::dispatch_song_context_action(
        &weak,
        &state_manager,
        &song_models,
        ACTION_REMOVE_FROM_PLAYLIST,
    );
    super::dispatch_song_context_action(
        &weak,
        &state_manager,
        &song_models,
        &format!("{PREFIX_GOTO_ALBUM}alb_test"),
    );
    super::dispatch_song_context_action(
        &weak,
        &state_manager,
        &song_models,
        &format!("{PREFIX_GOTO_ARTIST}art_test"),
    );

    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_build_playlist_context_menu_items(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let state_manager = sm;
    let playlist = PlaylistModel {
        id: "pl_1".into(),
        title: "Favorites".into(),
        ..Default::default()
    };
    let playlist_models = ModelRc::new(slint::VecModel::from(vec![playlist]));

    let items = build_playlist_context_menu_items(&main_window, state_manager, &playlist_models);

    assert_eq!(items.row_count(), 2);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_handle_extension_context_action_prefixes(
    _main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let state_manager = sm;

    let handled_native = handle_extension_context_action(&state_manager, ACTION_PLAY_NOW).await;
    assert!(!handled_native);

    let handled_bad_prefix =
        handle_extension_context_action(&state_manager, &format!("{PREFIX_EXTENSION}no_colon"))
            .await;
    assert!(!handled_bad_prefix);

    let handled_ext = handle_extension_context_action(
        &state_manager,
        &format!("{PREFIX_EXTENSION}unknown_pkg:my_action"),
    )
    .await;
    assert!(handled_ext);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_dispatch_song_context_action_new_playlist(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let state_manager = sm;

    let song = crate::SongModel {
        id: "song_new_pl".into(),
        title: "Song New PL".into(),
        ..Default::default()
    };
    let song_models = ModelRc::new(slint::VecModel::from(vec![song]));
    let weak = main_window.as_weak();

    super::dispatch_song_context_action(
        &weak,
        &state_manager,
        &song_models,
        ACTION_ADD_TO_PLAYLIST_NEW,
    );

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_build_entity_context_menu_items(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let state_manager = sm;

    let album_models = ModelRc::new(slint::VecModel::from(vec![AlbumModel::default()]));
    let artist_models = ModelRc::new(slint::VecModel::from(vec![ArtistModel::default()]));
    let genre_models = ModelRc::new(slint::VecModel::from(vec![GenreModel::default()]));

    let album_items = build_album_context_menu_items(&main_window, &state_manager, &album_models);
    let artist_items =
        build_artist_context_menu_items(&main_window, &state_manager, &artist_models);
    let genre_items = build_genre_context_menu_items(&main_window, &state_manager, &genre_models);

    assert_eq!(album_items.row_count(), 5);
    assert_eq!(artist_items.row_count(), 5);
    assert_eq!(genre_items.row_count(), 5);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_dispatch_entity_context_actions(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let state_manager = sm;
    let weak = main_window.as_weak();

    let album_models = ModelRc::new(slint::VecModel::from(vec![AlbumModel::default()]));
    let artist_models = ModelRc::new(slint::VecModel::from(vec![ArtistModel::default()]));
    let genre_models = ModelRc::new(slint::VecModel::from(vec![GenreModel::default()]));

    dispatch_album_context_action(
        &weak,
        &state_manager,
        &album_models,
        ACTION_ADD_TO_PLAYLIST_NEW,
    );
    dispatch_artist_context_action(&weak, &state_manager, &artist_models, ACTION_PLAY_NOW);
    dispatch_genre_context_action(&weak, &state_manager, &genre_models, ACTION_ADD_TO_QUEUE);

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_build_artist_context_menu_items_on_artist_content_attaches_extensions_submenu(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    main_window
        .global::<AppProps>()
        .set_active_page(Pages::ArtistContent);
    main_window
        .global::<ArtistContentPageProps>()
        .set_extension_providers(ModelRc::new(slint::VecModel::from(vec![
            ExtensionProviderItem {
                id: "app.moosync.ext_a".into(),
                name: "Ext A".into(),
                enabled: true,
            },
            ExtensionProviderItem {
                id: "app.moosync.ext_b".into(),
                name: "Ext B".into(),
                enabled: false,
            },
        ])));
    let artist_models = ModelRc::new(slint::VecModel::from(vec![ArtistModel::default()]));

    let items = build_artist_context_menu_items(&main_window, &sm, &artist_models);

    let ext_item = (0..items.row_count())
        .filter_map(|i| items.row_data(i))
        .find(|item| item.action_id == "extensions")
        .expect("Extensions submenu item should be present");
    assert!(ext_item.has_sub_menu);
    assert_eq!(ext_item.sub_items.row_count(), 2);
    let first = ext_item.sub_items.row_data(0).unwrap();
    let second = ext_item.sub_items.row_data(1).unwrap();
    assert_eq!(
        first.action_id,
        format!("{PREFIX_TOGGLE_EXTENSION}app.moosync.ext_a")
    );
    assert_eq!(first.title, "Ext A");
    assert_eq!(first.extension_package, "app.moosync.ext_a");
    assert!(first.checkable);
    assert!(first.checked);
    assert_eq!(
        second.action_id,
        format!("{PREFIX_TOGGLE_EXTENSION}app.moosync.ext_b")
    );
    assert_eq!(second.title, "Ext B");
    assert_eq!(second.extension_package, "app.moosync.ext_b");
    assert!(second.checkable);
    assert!(!second.checked);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_build_artist_context_menu_items_on_artists_page_omits_extensions_submenu(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    main_window
        .global::<AppProps>()
        .set_active_page(Pages::Artists);
    main_window
        .global::<ArtistContentPageProps>()
        .set_extension_providers(ModelRc::new(slint::VecModel::from(vec![
            ExtensionProviderItem {
                id: "app.moosync.ext_a".into(),
                name: "Ext A".into(),
                enabled: false,
            },
        ])));
    let artist_models = ModelRc::new(slint::VecModel::from(vec![ArtistModel::default()]));

    let items = build_artist_context_menu_items(&main_window, &sm, &artist_models);

    let has_ext = (0..items.row_count())
        .filter_map(|i| items.row_data(i))
        .any(|item| item.action_id == "extensions");
    assert!(!has_ext);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_build_album_context_menu_items_on_album_content_attaches_extensions_submenu(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    main_window
        .global::<AppProps>()
        .set_active_page(Pages::AlbumContent);
    main_window
        .global::<AlbumContentPageProps>()
        .set_extension_providers(ModelRc::new(slint::VecModel::from(vec![
            ExtensionProviderItem {
                id: "app.moosync.ext_album".into(),
                name: "Album Ext".into(),
                enabled: false,
            },
        ])));
    let album_models = ModelRc::new(slint::VecModel::from(vec![AlbumModel::default()]));

    let items = build_album_context_menu_items(&main_window, &sm, &album_models);

    let ext_item = (0..items.row_count())
        .filter_map(|i| items.row_data(i))
        .find(|item| item.action_id == "extensions")
        .expect("Extensions submenu item should be present");
    assert!(ext_item.has_sub_menu);
    assert_eq!(ext_item.sub_items.row_count(), 1);
    let sub = ext_item.sub_items.row_data(0).unwrap();
    assert_eq!(
        sub.action_id,
        format!("{PREFIX_TOGGLE_EXTENSION}app.moosync.ext_album")
    );
    assert!(sub.checkable);
    assert!(!sub.checked);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_build_playlist_context_menu_items_on_playlist_content_attaches_extensions_submenu(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    main_window
        .global::<AppProps>()
        .set_active_page(Pages::PlaylistContent);
    main_window
        .global::<PlaylistContentPageProps>()
        .set_extension_providers(ModelRc::new(slint::VecModel::from(vec![
            ExtensionProviderItem {
                id: "app.moosync.ext_pl".into(),
                name: "Playlist Ext".into(),
                enabled: true,
            },
        ])));
    let playlist_models = ModelRc::new(slint::VecModel::from(vec![PlaylistModel::default()]));

    let items = build_playlist_context_menu_items(&main_window, sm, &playlist_models);

    let ext_item = (0..items.row_count())
        .filter_map(|i| items.row_data(i))
        .find(|item| item.action_id == "extensions")
        .expect("Extensions submenu item should be present");
    assert!(ext_item.has_sub_menu);
    assert_eq!(ext_item.sub_items.row_count(), 1);
    let sub = ext_item.sub_items.row_data(0).unwrap();
    assert_eq!(
        sub.action_id,
        format!("{PREFIX_TOGGLE_EXTENSION}app.moosync.ext_pl")
    );
    assert!(sub.checkable);
    assert!(sub.checked);
}

#[rstest]
#[case(Pages::ArtistContent)]
#[case(Pages::AlbumContent)]
#[case(Pages::PlaylistContent)]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_handle_toggle_extension_context_action_toggles_active_page_provider(
    main_window: MainWindow,
    #[case] page: Pages,
) {
    let captured = std::rc::Rc::new(std::cell::RefCell::new(None::<(String, bool)>));
    let cap_clone = captured.clone();
    let provider = ModelRc::new(slint::VecModel::from(vec![ExtensionProviderItem {
        id: "app.moosync.ext_toggle".into(),
        name: "Toggle Ext".into(),
        enabled: false,
    }]));
    main_window.global::<AppProps>().set_active_page(page);
    match page {
        Pages::ArtistContent => {
            main_window
                .global::<ArtistContentPageProps>()
                .set_extension_providers(provider);
            main_window
                .global::<AppCallbacks>()
                .on_toggle_artist_content_extension(move |id, enabled| {
                    *cap_clone.borrow_mut() = Some((id.to_string(), enabled));
                });
        }
        Pages::AlbumContent => {
            main_window
                .global::<AlbumContentPageProps>()
                .set_extension_providers(provider);
            main_window
                .global::<AppCallbacks>()
                .on_toggle_album_content_extension(move |id, enabled| {
                    *cap_clone.borrow_mut() = Some((id.to_string(), enabled));
                });
        }
        Pages::PlaylistContent => {
            main_window
                .global::<PlaylistContentPageProps>()
                .set_extension_providers(provider);
            main_window
                .global::<AppCallbacks>()
                .on_toggle_playlist_content_extension(move |id, enabled| {
                    *cap_clone.borrow_mut() = Some((id.to_string(), enabled));
                });
        }
        _ => unreachable!(),
    }
    let weak = main_window.as_weak();

    let ignored = handle_toggle_extension_context_action(&weak, ACTION_PLAY_NOW);
    let handled = handle_toggle_extension_context_action(
        &weak,
        &format!("{PREFIX_TOGGLE_EXTENSION}app.moosync.ext_toggle"),
    );

    assert!(!ignored);
    assert!(handled);
    assert_eq!(
        *captured.borrow(),
        Some(("app.moosync.ext_toggle".to_string(), true))
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_populate_navigation_items_uses_name_fallback_without_ids(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let artist_one = ArtistModel {
        title: "The Chainsmokers".into(),
        ..Default::default()
    };
    let artist_two = ArtistModel {
        title: "ROZES".into(),
        ..Default::default()
    };
    let song = crate::SongModel {
        id: "explore_1".into(),
        title: "Roses".into(),
        album_name: "Bouquet".into(),
        artists: ModelRc::new(slint::VecModel::from(vec![artist_one, artist_two])),
        ..Default::default()
    };
    let song_models = ModelRc::new(slint::VecModel::from(vec![song]));

    let items = build_song_context_menu_items(&main_window, sm, &song_models);

    let album_item = (0..items.row_count())
        .filter_map(|i| items.row_data(i))
        .find(|item| item.action_id.starts_with(PREFIX_GOTO_ALBUM))
        .unwrap();
    let artist_menu = (0..items.row_count())
        .filter_map(|i| items.row_data(i))
        .find(|item| item.action_id == super::ACTION_GOTO_ARTIST)
        .unwrap();
    assert_eq!(album_item.action_id.as_str(), "goto_album:name:Bouquet");
    assert_eq!(artist_menu.sub_items.row_count(), 2);
    assert_eq!(
        artist_menu
            .sub_items
            .row_data(0)
            .unwrap()
            .action_id
            .as_str(),
        "goto_artist:name:The Chainsmokers"
    );
    assert_eq!(
        artist_menu
            .sub_items
            .row_data(1)
            .unwrap()
            .action_id
            .as_str(),
        "goto_artist:name:ROZES"
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_goto_album_and_artist_preserve_remote_metadata(
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let db = sm.get_database();
    let remote_song = songs_proto::moosync::types::Song {
        song: Some(songs_proto::moosync::types::InnerSong {
            id: Some("taste_1".into()),
            title: Some("Roses".into()),
            extension: Some("app.moosync.taste_explorer".into()),
            song_cover_path_high: Some("https://example.com/roses.jpg".into()),
            ..Default::default()
        }),
        album: Some(songs_proto::moosync::types::Album {
            album_name: Some("Bouquet".into()),
            ..Default::default()
        }),
        artists: vec![songs_proto::moosync::types::Artist {
            artist_name: Some("The Chainsmokers".into()),
            ..Default::default()
        }],
        ..Default::default()
    };

    let resolved_album =
        super::resolve_goto_album(&db, "name:Bouquet", std::slice::from_ref(&remote_song)).await;
    let resolved_artist =
        super::resolve_goto_artist(&db, "name:The Chainsmokers", &[remote_song]).await;

    assert_eq!(resolved_album.album_name.as_deref(), Some("Bouquet"));
    assert_eq!(
        resolved_album.album_artist.as_deref(),
        Some("The Chainsmokers")
    );
    assert_eq!(
        resolved_album.album_coverpath_high.as_deref(),
        Some("https://example.com/roses.jpg")
    );
    assert_eq!(
        resolved_album.extension.as_deref(),
        Some("app.moosync.taste_explorer")
    );
    assert_eq!(
        resolved_artist.artist_name.as_deref(),
        Some("The Chainsmokers")
    );
    assert_eq!(
        resolved_artist.extension.as_deref(),
        Some("app.moosync.taste_explorer")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_add_to_library_menu_visibility_and_action(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let remote_song = Song {
        song: Some(InnerSong {
            id: Some("spotify:track:lib_1".to_string()),
            title: Some("Remote Library Track".to_string()),
            r#type: SongType::Url as i32,
            extension: Some("app.moosync.spotify".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let local_song = Song {
        song: Some(InnerSong {
            id: Some("local_1".to_string()),
            title: Some("Local Track".to_string()),
            path: Some("/music/local.mp3".to_string()),
            r#type: SongType::Local as i32,
            ..Default::default()
        }),
        ..Default::default()
    };
    let remote_models = ModelRc::new(VecModel::from(vec![SongModel::from(remote_song.clone())]));
    let local_models = ModelRc::new(VecModel::from(vec![SongModel::from(local_song)]));

    main_window
        .global::<AppProps>()
        .set_active_page(Pages::Search);
    let search_remote_items =
        super::build_song_context_menu_items(&main_window, sm.clone(), &remote_models);
    let search_local_items =
        super::build_song_context_menu_items(&main_window, sm.clone(), &local_models);

    main_window
        .global::<AppProps>()
        .set_active_page(Pages::AllSongs);
    let all_songs_remote_items =
        super::build_song_context_menu_items(&main_window, sm.clone(), &remote_models);

    main_window
        .global::<AppProps>()
        .set_active_page(Pages::PlaylistContent);
    main_window
        .global::<PlaylistsPageProps>()
        .set_selected_playlist(PlaylistModel {
            id: "remote_pl_1".into(),
            title: "Remote Mix".into(),
            extension: "app.moosync.spotify".into(),
            ..Default::default()
        });
    let playlist_remote_items =
        super::build_song_context_menu_items(&main_window, sm.clone(), &remote_models);

    super::execute_song_context_action_with_origin(
        main_window.as_weak(),
        sm.clone(),
        vec![remote_song],
        ACTION_ADD_TO_LIBRARY,
        PlaybackSource::Playlist,
    )
    .await;

    let has_action = |items: &ModelRc<ContextMenuItem>| {
        (0..items.row_count()).any(|idx| {
            items
                .row_data(idx)
                .is_some_and(|item| item.action_id == ACTION_ADD_TO_LIBRARY)
        })
    };
    let db = sm.get_database();
    let library_songs = db
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong {
                show_in_library: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    let saved_playlists = db
        .get_playlists(
            Playlist {
                playlist_id: Some("remote_pl_1".to_string()),
                ..Default::default()
            },
            true,
        )
        .await
        .unwrap();
    let linked_songs = db.get_playlist_songs("remote_pl_1").await.unwrap();

    assert!(has_action(&search_remote_items));
    assert!(!has_action(&search_local_items));
    assert!(!has_action(&all_songs_remote_items));
    assert!(has_action(&playlist_remote_items));
    assert_eq!(library_songs.len(), 1);
    assert_eq!(
        library_songs[0].song.as_ref().and_then(|s| s.id.as_deref()),
        Some("spotify:track:lib_1")
    );
    assert_eq!(saved_playlists.len(), 1);
    assert_eq!(saved_playlists[0].playlist_name, "Remote Mix");
    assert_eq!(linked_songs.len(), 1);
}
