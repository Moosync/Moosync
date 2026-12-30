use assertables::assert_ok;
use extensions_proto::moosync::types::ExtensionProviderScope;
use rstest::rstest;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use songs_proto::moosync::types::{Artist, InnerSong, Song};
use tracing_test::traced_test;

use crate::{
    ArtistContentPageProps, ArtistsPageProps, ExtensionProviderItem, MainWindow, SongModel,
    main_content::artist_content::{ArtistContentPageHandler, ArtistSongProvider},
    pages::PageHandler,
    test_utils::{TestSlintSmContext, main_window, state_manager_fixture},
    utils::EntitySongProvider,
};

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_artist_song_provider_extension_scope() {
    let scope = ArtistSongProvider::extension_scope();

    assert_eq!(scope, Some(ExtensionProviderScope::ArtistSongs));
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_artist_song_provider_get_entity(main_window: MainWindow) {
    let artist = Artist {
        artist_name: Some("Selected Artist".into()),
        extension: Some("ext.pkg".into()),
        ..Default::default()
    };
    main_window
        .global::<ArtistsPageProps>()
        .set_selected_artist(artist.into());

    let (ret_artist, ext) = ArtistSongProvider::get_entity(&main_window);

    assert_eq!(ret_artist.artist_name.as_deref(), Some("Selected Artist"));
    assert_eq!(ext.as_str(), "ext.pkg");
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_artist_song_provider_set_and_get_songs(main_window: MainWindow) {
    let dummy_songs = vec![SongModel::default(), SongModel::default()];
    let model = ModelRc::new(VecModel::from(dummy_songs));

    ArtistSongProvider::set_songs(&main_window, model);
    let songs = ArtistSongProvider::get_songs(&main_window);

    assert_eq!(songs.len(), 2);
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_artist_song_provider_clear_ui(main_window: MainWindow) {
    let dummy_songs = vec![SongModel::default()];
    let dummy_exts = vec![ExtensionProviderItem::default()];
    ArtistSongProvider::set_songs(&main_window, ModelRc::new(VecModel::from(dummy_songs)));
    ArtistSongProvider::set_extensions(&main_window, ModelRc::new(VecModel::from(dummy_exts)));

    ArtistSongProvider::clear_ui(&main_window);

    assert_eq!(
        main_window
            .global::<ArtistContentPageProps>()
            .get_songs()
            .row_count(),
        0
    );
    assert_eq!(
        main_window
            .global::<ArtistContentPageProps>()
            .get_extension_providers()
            .row_count(),
        0
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_artist_song_provider_fetch_local_songs_success(
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let artist = Artist {
        artist_name: Some("Target Artist".into()),
        ..Default::default()
    };
    let song = Song {
        song: Some(InnerSong {
            id: Some("s_art_content".into()),
            title: Some("Song By Target Artist".into()),
            path: Some("/music/target_art.mp3".into()),
            ..Default::default()
        }),
        artists: vec![artist.clone()],
        ..Default::default()
    };
    let db = sm.get_database();
    assert_ok!(db.insert_songs(vec![song]).await);

    let songs_res = ArtistSongProvider::fetch_local_songs(&sm, artist).await;

    assert_ok!(&songs_res);
    let songs = songs_res.unwrap();
    assert_eq!(songs.len(), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_artist_content_page_handler_on_hide(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let dummy_songs = vec![SongModel::default(), SongModel::default()];
    main_window
        .global::<ArtistContentPageProps>()
        .set_songs(ModelRc::new(VecModel::from(dummy_songs)));
    let handler = ArtistContentPageHandler::new(&main_window, &state_manager);

    handler.on_hide();

    assert_eq!(
        main_window
            .global::<ArtistContentPageProps>()
            .get_songs()
            .row_count(),
        0
    );
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_pick_best_matching_artist_prefers_exact_case_insensitive_match() {
    let candidates = vec![
        Artist {
            artist_id: Some("ar1".into()),
            artist_name: Some("The Chainsmokers Tribute".into()),
            ..Default::default()
        },
        Artist {
            artist_id: Some("ar2".into()),
            artist_name: Some("the chainsmokers".into()),
            ..Default::default()
        },
    ];

    let matched = super::artist_content::pick_best_matching_artist(&candidates, "The Chainsmokers");

    assert_eq!(
        matched.and_then(|artist| artist.artist_id).as_deref(),
        Some("ar2")
    );
}
