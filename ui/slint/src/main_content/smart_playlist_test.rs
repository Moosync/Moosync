use assertables::{assert_err, assert_ok};
use rstest::rstest;
use songs_proto::moosync::types::{
    Artist, GetSongOptions, InnerSong, Playlist, SearchableSong, Song, SongType,
};
use tracing_test::traced_test;

use crate::{
    main_content::smart_playlist::{
        default_smart_playlist_name, parse_csv_tokens, persist_smart_playlist,
    },
    test_utils::{TestSlintSmContext, state_manager_fixture},
};

#[rstest]
#[case("en, hi; pa\nes", vec!["en", "hi", "pa", "es"])]
#[case("  , ; ", vec![])]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_csv_tokens(#[case] raw: &str, #[case] expected: Vec<&str>) {
    let tokens = parse_csv_tokens(raw);

    assert_eq!(tokens, expected);
}

#[rstest]
#[case("Custom", "focus", &["indie"], &["en"], "Custom")]
#[case("", "focus", &["indie"], &["en"], "indie Smart Mix")]
#[case("", "focus", &[], &["hi"], "hi Smart Mix")]
#[case("", "focus", &[], &[], "Focus Smart Mix")]
#[case("", "auto", &[], &[], "Smart Mix")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_default_smart_playlist_name(
    #[case] raw_name: &str,
    #[case] mood: &str,
    #[case] genres: &[&str],
    #[case] languages: &[&str],
    #[case] expected: &str,
) {
    let genres: Vec<String> = genres.iter().map(|s| (*s).to_string()).collect();
    let languages: Vec<String> = languages.iter().map(|s| (*s).to_string()).collect();

    let name = default_smart_playlist_name(raw_name, mood, &genres, &languages);

    assert_eq!(name, expected);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_persist_smart_playlist_requires_at_least_one_provider(
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;

    let result = persist_smart_playlist(&sm, "Mix", "focus", "", "", vec![], vec![]).await;

    assert_err!(result);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_persist_smart_playlist_stores_config_and_hides_remote_seeds_from_all_songs(
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let remote_seed = Song {
        song: Some(InnerSong {
            id: Some("remote:seed_1".to_string()),
            title: Some("Remote Seed".to_string()),
            r#type: SongType::Url as i32,
            extension: Some("app.test.remote".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Remote Artist".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };

    let result = persist_smart_playlist(
        &sm,
        "Night Drive",
        "lowkey",
        "en, hi",
        "synthwave",
        vec![remote_seed],
        vec!["app.moosync.taste_explorer".to_string()],
    )
    .await;

    assert_ok!(&result);
    let (playlist_id, playlist_name) = result.unwrap();
    assert_eq!(playlist_name, "Night Drive");
    let db = sm.get_database();
    let stored = db
        .get_playlists(
            Playlist {
                playlist_id: Some(playlist_id.clone()),
                ..Default::default()
            },
            true,
        )
        .await
        .unwrap();
    let bridge_songs = db.get_playlist_songs(&playlist_id).await.unwrap();
    let visible_songs = db
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong {
                show_in_library: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(stored.len(), 1);
    let config = stored[0].smart_playlist_config.as_ref().unwrap();
    assert_eq!(config.mood, "lowkey");
    assert_eq!(config.languages, vec!["en", "hi"]);
    assert_eq!(config.genres, vec!["synthwave"]);
    assert_eq!(config.seed_song_ids, vec!["remote:seed_1"]);
    assert_eq!(config.providers, vec!["app.moosync.taste_explorer"]);
    assert!(bridge_songs.is_empty());
    assert!(visible_songs.is_empty());
}
