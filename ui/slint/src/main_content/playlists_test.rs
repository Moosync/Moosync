use assertables::assert_ok;
use rstest::rstest;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use songs_proto::moosync::types::{Album, Artist, Genre, InnerSong, Playlist, Song, SongType};
use tracing_test::traced_test;

use crate::{
    ContextMenuCallbacks, MainWindow, PlaylistModel, PlaylistsPageProps,
    main_content::playlists::{
        PlaylistListProvider, PlaylistsPageHandler, extract_song_covers,
        is_non_music_youtube_playlist,
    },
    pages::PageHandler,
    test_utils::{TestSlintSmContext, main_window, state_manager_fixture},
    utils::EntityListProvider,
};

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_playlist_list_provider_name() {
    let name = PlaylistListProvider::name();

    assert_eq!(name, "Playlists");
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_playlist_list_provider_to_model() {
    let playlist = Playlist {
        playlist_name: "My Test Playlist".into(),
        ..Default::default()
    };

    let model = PlaylistListProvider::to_model(playlist);

    assert_eq!(model.title.as_str(), "My Test Playlist");
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_playlist_list_provider_set_models(main_window: MainWindow) {
    let dummy_playlists = vec![PlaylistModel::default(), PlaylistModel::default()];
    let model = ModelRc::new(VecModel::from(dummy_playlists));

    PlaylistListProvider::set_models(&main_window, model);

    assert_eq!(
        main_window
            .global::<PlaylistsPageProps>()
            .get_playlists()
            .row_count(),
        2
    );
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_playlist_list_provider_clear_models(main_window: MainWindow) {
    let dummy_playlists = vec![PlaylistModel::default(), PlaylistModel::default()];
    let model = ModelRc::new(VecModel::from(dummy_playlists));
    PlaylistListProvider::set_models(&main_window, model);

    PlaylistListProvider::clear_models(&main_window);

    assert_eq!(
        main_window
            .global::<PlaylistsPageProps>()
            .get_playlists()
            .row_count(),
        0
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_playlist_list_provider_fetch_entities_success(
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let playlist = Playlist {
        playlist_name: "My Test Playlist".into(),
        ..Default::default()
    };
    let db = sm.get_database();
    assert_ok!(db.create_playlist_with_songs(playlist, &[]).await);

    let entities_res = PlaylistListProvider::fetch_entities(&sm).await;

    assert_ok!(&entities_res);
    let entities = entities_res.unwrap();
    assert_eq!(entities.len(), 1);
    assert_eq!(entities[0].playlist_name.as_str(), "My Test Playlist");
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_playlists_page_handler_on_hide(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let dummy_playlists = vec![PlaylistModel::default(), PlaylistModel::default()];
    main_window
        .global::<PlaylistsPageProps>()
        .set_playlists(ModelRc::new(VecModel::from(dummy_playlists)));
    let handler = PlaylistsPageHandler::new(&main_window, &state_manager);

    handler.on_hide();

    assert_eq!(
        main_window
            .global::<PlaylistsPageProps>()
            .get_playlists()
            .row_count(),
        0
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_playlists_page_handler_initialize_and_context_menu(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let handler = PlaylistsPageHandler::new(&main_window, &state_manager);
    handler.initialize();

    let playlist_model = PlaylistModel {
        id: "p1".into(),
        title: "Playlist 1".into(),
        ..Default::default()
    };
    let models = ModelRc::new(VecModel::from(vec![playlist_model]));

    let callbacks = main_window.global::<ContextMenuCallbacks>();
    let items = callbacks.invoke_get_playlist_menu_items(models.clone());
    assert!(items.row_count() > 0);

    callbacks.invoke_playlist_action(models.clone(), "other_action".into());
    callbacks.invoke_playlist_action(models, "extension:sample_pkg:test_action".into());
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_playlists_page_handler_delete_action(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let playlist = Playlist {
        playlist_name: "To Delete".into(),
        ..Default::default()
    };
    let db = state_manager.get_database();
    let id = db.create_playlist(playlist).await.unwrap();

    PlaylistsPageHandler::handle_playlist_action(
        main_window.as_weak(),
        state_manager.clone(),
        vec![Playlist {
            playlist_id: Some(id.clone()),
            ..Default::default()
        }],
        "delete_playlist".into(),
    )
    .await;

    let local = PlaylistListProvider::get_local_playlists(&state_manager)
        .await
        .unwrap();
    assert!(local.iter().all(|p| p.playlist_id.as_deref() != Some(&id)));
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_playlist_list_provider_set_loading(main_window: MainWindow) {
    PlaylistListProvider::set_loading(&main_window, true);
    assert!(main_window.global::<PlaylistsPageProps>().get_is_loading());

    PlaylistListProvider::clear_models(&main_window);
    assert!(!main_window.global::<PlaylistsPageProps>().get_is_loading());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_playlists_page_handler_on_show_and_hide_loading(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let handler = PlaylistsPageHandler::new(&main_window, &sm);

    handler.on_show();
    assert!(main_window.global::<PlaylistsPageProps>().get_is_loading());

    handler.on_hide();
    assert!(!main_window.global::<PlaylistsPageProps>().get_is_loading());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_extract_song_covers_deduplicates_and_caps() {
    let songs = vec![
        Song {
            song: Some(InnerSong {
                song_cover_path_high: Some("https://example.com/1.jpg".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        Song {
            song: Some(InnerSong {
                song_cover_path_high: Some("https://example.com/1.jpg".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        Song {
            song: Some(InnerSong {
                song_cover_path_low: Some("https://example.com/2.jpg".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        Song {
            song: Some(InnerSong {
                song_cover_path_high: Some("https://example.com/3.jpg".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
    ];

    let covers = extract_song_covers(&songs, 2);

    assert_eq!(
        covers,
        vec![
            "https://example.com/1.jpg".to_string(),
            "https://example.com/2.jpg".to_string(),
        ]
    );
}

#[rstest]
#[case("app.moosync.youtube.js", "youtube:VLWL", "My List", true)]
#[case("app.moosync.youtube.js", "youtube:LL", "Custom Name", true)]
#[case("app.moosync.youtube.js", "youtube:PL123", "Watch Later", true)]
#[case("app.moosync.youtube.js", "youtube:PL456", "Liked Videos", true)]
#[case("app.moosync.youtube.js", "youtube:PL789", "Gym Mix", false)]
#[case("app.moosync.spotify", "spotify:VLWL", "Watch Later", false)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_non_music_youtube_playlist(
    #[case] extension: &str,
    #[case] id: &str,
    #[case] name: &str,
    #[case] expected: bool,
) {
    let playlist = Playlist {
        playlist_id: Some(id.to_string()),
        playlist_name: name.to_string(),
        extension: Some(extension.to_string()),
        ..Default::default()
    };

    let result = is_non_music_youtube_playlist(&playlist);

    assert_eq!(result, expected);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_save_playlist_to_local_library_populates_entities_without_duplicates(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let remote_playlist = Playlist {
        playlist_id: Some("spotify_pl_1".to_string()),
        playlist_name: "Saved Spotify Mix".to_string(),
        extension: Some("app.moosync.spotify_free".to_string()),
        ..Default::default()
    };
    let remote_songs = vec![Song {
        song: Some(InnerSong {
            id: Some("spotify_free:track:save1".to_string()),
            title: Some("Saved Track".to_string()),
            r#type: SongType::Url as i32,
            song_cover_path_high: Some("https://img.example/save.jpg".to_string()),
            ..Default::default()
        }),
        album: Some(Album {
            album_name: Some("Saved Album".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Saved Artist".to_string()),
            ..Default::default()
        }],
        genre: vec![Genre {
            genre_name: Some("Electronic".to_string()),
            ..Default::default()
        }],
    }];

    PlaylistsPageHandler::save_playlist_to_local_library(
        main_window.as_weak(),
        sm.clone(),
        remote_playlist.clone(),
        Some(remote_songs.clone()),
    )
    .await;
    PlaylistsPageHandler::save_playlist_to_local_library(
        main_window.as_weak(),
        sm.clone(),
        remote_playlist,
        Some(remote_songs),
    )
    .await;

    let db = sm.get_database();
    let local_playlists = db
        .get_playlists(
            Playlist {
                playlist_name: "Saved Spotify Mix".to_string(),
                ..Default::default()
            },
            true,
        )
        .await
        .unwrap();
    let albums = db.get_albums(Album::default(), false).await.unwrap();
    let artists = db.get_artists(Artist::default(), false).await.unwrap();
    let genres = db.get_genres(Genre::default(), false).await.unwrap();
    assert_eq!(local_playlists.len(), 1);
    assert_eq!(local_playlists[0].extension, None);
    assert_eq!(albums.len(), 1);
    assert_eq!(albums[0].album_name.as_deref(), Some("Saved Album"));
    assert_eq!(
        albums[0].album_coverpath_high.as_deref(),
        Some("https://img.example/save.jpg")
    );
    assert_eq!(artists.len(), 1);
    assert_eq!(artists[0].artist_name.as_deref(), Some("Saved Artist"));
    assert_eq!(genres.len(), 1);
    assert_eq!(genres[0].genre_name.as_deref(), Some("Electronic"));
}
