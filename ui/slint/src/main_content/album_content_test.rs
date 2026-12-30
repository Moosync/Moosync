use assertables::assert_ok;
use extensions_proto::moosync::types::ExtensionProviderScope;
use rstest::rstest;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use songs_proto::moosync::types::{Album, InnerSong, Song};
use tracing_test::traced_test;

use crate::{
    AlbumContentPageProps, AlbumsPageProps, ExtensionProviderItem, MainWindow, SongModel,
    main_content::album_content::{AlbumContentPageHandler, AlbumSongProvider},
    pages::PageHandler,
    test_utils::{TestSlintSmContext, main_window, state_manager_fixture},
    utils::EntitySongProvider,
};

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_album_song_provider_extension_scope() {
    let scope = AlbumSongProvider::extension_scope();

    assert_eq!(scope, Some(ExtensionProviderScope::AlbumSongs));
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_album_song_provider_get_entity(main_window: MainWindow) {
    let album = Album {
        album_name: Some("Selected Album".into()),
        extension: Some("ext.pkg".into()),
        ..Default::default()
    };
    main_window
        .global::<AlbumsPageProps>()
        .set_selected_album(album.into());

    let (ret_album, ext) = AlbumSongProvider::get_entity(&main_window);

    assert_eq!(ret_album.album_name.as_deref(), Some("Selected Album"));
    assert_eq!(ext.as_str(), "ext.pkg");
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_album_song_provider_set_and_get_songs(main_window: MainWindow) {
    let dummy_songs = vec![SongModel::default(), SongModel::default()];
    let model = ModelRc::new(VecModel::from(dummy_songs));

    AlbumSongProvider::set_songs(&main_window, model);
    let songs = AlbumSongProvider::get_songs(&main_window);

    assert_eq!(songs.len(), 2);
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_album_song_provider_clear_ui(main_window: MainWindow) {
    let dummy_songs = vec![SongModel::default()];
    let dummy_exts = vec![ExtensionProviderItem::default()];
    AlbumSongProvider::set_songs(&main_window, ModelRc::new(VecModel::from(dummy_songs)));
    AlbumSongProvider::set_extensions(&main_window, ModelRc::new(VecModel::from(dummy_exts)));

    AlbumSongProvider::clear_ui(&main_window);

    assert_eq!(
        main_window
            .global::<AlbumContentPageProps>()
            .get_songs()
            .row_count(),
        0
    );
    assert_eq!(
        main_window
            .global::<AlbumContentPageProps>()
            .get_extension_providers()
            .row_count(),
        0
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_album_song_provider_fetch_local_songs_success(
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let album = Album {
        album_name: Some("Target Album".into()),
        ..Default::default()
    };
    let song = Song {
        song: Some(InnerSong {
            id: Some("s_alb_content".into()),
            title: Some("Song In Target Album".into()),
            path: Some("/music/target_alb.mp3".into()),
            ..Default::default()
        }),
        album: Some(album.clone()),
        ..Default::default()
    };
    let db = sm.get_database();
    assert_ok!(db.insert_songs(vec![song]).await);

    let songs_res = AlbumSongProvider::fetch_local_songs(&sm, album).await;

    assert_ok!(&songs_res);
    let songs = songs_res.unwrap();
    assert_eq!(songs.len(), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_album_content_page_handler_on_hide(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let dummy_songs = vec![SongModel::default(), SongModel::default()];
    main_window
        .global::<AlbumContentPageProps>()
        .set_songs(ModelRc::new(VecModel::from(dummy_songs)));
    let handler = AlbumContentPageHandler::new(&main_window, &state_manager);

    handler.on_hide();

    assert_eq!(
        main_window
            .global::<AlbumContentPageProps>()
            .get_songs()
            .row_count(),
        0
    );
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_pick_best_matching_album_prefers_exact_and_artist_match() {
    let candidates = vec![
        Album {
            album_id: Some("a1".into()),
            album_name: Some("Bouquet (Deluxe)".into()),
            album_artist: Some("Other".into()),
            ..Default::default()
        },
        Album {
            album_id: Some("a2".into()),
            album_name: Some("Bouquet".into()),
            album_artist: Some("Someone Else".into()),
            ..Default::default()
        },
        Album {
            album_id: Some("a3".into()),
            album_name: Some("bouquet".into()),
            album_artist: Some("The Chainsmokers".into()),
            ..Default::default()
        },
    ];

    let matched = super::album_content::pick_best_matching_album(
        &candidates,
        "Bouquet",
        Some("The Chainsmokers"),
    );

    assert_eq!(
        matched.and_then(|album| album.album_id).as_deref(),
        Some("a3")
    );
}
