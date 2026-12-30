use std::collections::HashSet;

use extensions_proto::moosync::types::ExtensionDetail;
use rstest::rstest;
use slint::{ComponentHandle, Model};
use songs_proto::moosync::types::{Artist, InnerSong, Song};
use tracing_test::traced_test;

use crate::{
    ExplorePageProps, MainWindow,
    main_content::explore_feed::{
        ForYouWaveState, PROVIDER_KEY_FOR_YOU, PROVIDER_KEY_REDISCOVER,
        PROVIDER_KEY_TASTE_EXPLORER, append_for_you_songs, append_recommendation,
        is_song_suppressed, set_rediscover_feed, subtitle_for_provider, sync_active_feed,
        tag_extension_songs,
    },
    test_utils::{TestSlintSmContext, main_window, state_manager_fixture},
};

#[rstest]
#[case(
    PROVIDER_KEY_FOR_YOU,
    "For You",
    "Blended picks from your music providers"
)]
#[case(
    PROVIDER_KEY_REDISCOVER,
    "Rediscover",
    "Favorites you haven't played in a while"
)]
#[case(
    PROVIDER_KEY_TASTE_EXPLORER,
    "Taste Explorer",
    "Picked from your listening taste"
)]
#[case("ext.spotify", "Spotify", "Recommended by Spotify")]
#[case("ext.unknown", "", "")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_subtitle_for_provider(#[case] key: &str, #[case] name: &str, #[case] expected: &str) {
    let subtitle = subtitle_for_provider(key, name);

    assert_eq!(subtitle, expected);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_song_suppressed_matches_id_or_title_artist_key() {
    let song = Song {
        song: Some(InnerSong {
            id: Some("ext:1".to_string()),
            title: Some("Hello World".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("The Band".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let by_id = HashSet::from(["ext:1".to_string()]);
    let by_key = HashSet::from(["hello world|the band".to_string()]);
    let empty = HashSet::new();

    assert!(is_song_suppressed(&song, &by_id, &empty));
    assert!(is_song_suppressed(&song, &empty, &by_key));
    assert!(!is_song_suppressed(&song, &empty, &empty));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_tag_extension_songs_sets_missing_extension_only() {
    let mut songs = vec![
        Song {
            song: Some(InnerSong {
                id: Some("s1".to_string()),
                extension: None,
                ..Default::default()
            }),
            ..Default::default()
        },
        Song {
            song: Some(InnerSong {
                id: Some("s2".to_string()),
                extension: Some("existing.ext".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        },
    ];

    tag_extension_songs(&mut songs, Some("new.ext"));

    assert_eq!(
        songs[0].song.as_ref().unwrap().extension.as_deref(),
        Some("new.ext")
    );
    assert_eq!(
        songs[1].song.as_ref().unwrap().extension.as_deref(),
        Some("existing.ext")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_set_rediscover_feed_inserts_after_for_you_and_updates_in_place(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext {
        sm: state_manager, ..
    } = state_manager_fixture;
    let for_you_song = Song {
        song: Some(InnerSong {
            id: Some("fy:1".to_string()),
            title: Some("For You Track".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let rediscover_song = Song {
        song: Some(InnerSong {
            id: Some("rd:1".to_string()),
            title: Some("Rediscover Track".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    append_for_you_songs(&main_window, &state_manager, vec![for_you_song]);

    set_rediscover_feed(&main_window, &state_manager, vec![rediscover_song.clone()]);
    set_rediscover_feed(&main_window, &state_manager, vec![rediscover_song]);

    let tabs = main_window
        .global::<ExplorePageProps>()
        .get_provider_recommendations();
    assert_eq!(tabs.row_count(), 2);
    assert_eq!(
        tabs.row_data(0).unwrap().provider_extension.as_str(),
        PROVIDER_KEY_FOR_YOU
    );
    assert_eq!(
        tabs.row_data(1).unwrap().provider_extension.as_str(),
        PROVIDER_KEY_REDISCOVER
    );
    assert!(tabs.row_data(1).unwrap().is_builtin);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_for_you_wave_state_buffers_initial_batches_then_blends_late_arrivals() {
    let mut wave_state =
        ForYouWaveState::new(HashSet::from(["suppressed:1".to_string()]), HashSet::new());
    let batch_a = vec![
        Song {
            song: Some(InnerSong {
                id: Some("a:1".to_string()),
                title: Some("Alpha".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        },
        Song {
            song: Some(InnerSong {
                id: Some("suppressed:1".to_string()),
                title: Some("Blocked".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        },
    ];
    let batch_b = vec![Song {
        song: Some(InnerSong {
            id: Some("b:1".to_string()),
            title: Some("Beta".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    }];
    let late_batch = vec![
        Song {
            song: Some(InnerSong {
                id: Some("a:1".to_string()),
                title: Some("Alpha".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        },
        Song {
            song: Some(InnerSong {
                id: Some("c:1".to_string()),
                title: Some("Gamma".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        },
    ];

    let buffered_a = wave_state.ingest_provider_songs(batch_a);
    let buffered_b = wave_state.ingest_provider_songs(batch_b);
    let initial_wave = wave_state.flush_pending();
    let late_wave = wave_state.ingest_provider_songs(late_batch);

    assert!(buffered_a.is_empty());
    assert!(buffered_b.is_empty());
    assert_eq!(initial_wave.len(), 2);
    assert_eq!(late_wave.len(), 1);
    assert_eq!(
        late_wave[0].song.as_ref().and_then(|s| s.id.as_deref()),
        Some("c:1")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_sync_active_feed_respects_fallback_flag_and_inserts_for_you_first(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext {
        sm: state_manager, ..
    } = state_manager_fixture;
    let rediscover_song = Song {
        song: Some(InnerSong {
            id: Some("rd:1".to_string()),
            title: Some("Old Favorite".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let for_you_song = Song {
        song: Some(InnerSong {
            id: Some("fy:1".to_string()),
            title: Some("Fresh Pick".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    set_rediscover_feed(&main_window, &state_manager, vec![rediscover_song]);
    sync_active_feed(&main_window, false);
    let props = main_window.global::<ExplorePageProps>();
    let selected_without_fallback = props.get_selected_provider_key().to_string();
    let active_without_fallback = props.get_active_songs().row_count();

    sync_active_feed(&main_window, true);
    let selected_with_fallback = props.get_selected_provider_key().to_string();
    let active_with_fallback = props.get_active_songs().row_count();

    append_for_you_songs(&main_window, &state_manager, vec![for_you_song]);
    let tabs = props.get_provider_recommendations();

    assert_eq!(selected_without_fallback, PROVIDER_KEY_FOR_YOU);
    assert_eq!(active_without_fallback, 0);
    assert_eq!(selected_with_fallback, PROVIDER_KEY_REDISCOVER);
    assert_eq!(active_with_fallback, 1);
    assert_eq!(tabs.row_count(), 2);
    assert_eq!(
        tabs.row_data(0).unwrap().provider_extension.as_str(),
        PROVIDER_KEY_FOR_YOU
    );
    assert_eq!(
        tabs.row_data(1).unwrap().provider_extension.as_str(),
        PROVIDER_KEY_REDISCOVER
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_taste_explorer_feed_stays_ahead_of_extension_feeds(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext {
        sm: state_manager, ..
    } = state_manager_fixture;
    let make_item = |name: &str, key: &str| {
        let detail = ExtensionDetail {
            name: name.to_string(),
            package_name: key.to_string(),
            ..Default::default()
        };
        let song = Song {
            song: Some(InnerSong {
                id: Some(format!("{name}:1")),
                title: Some(format!("{name} Track")),
                ..Default::default()
            }),
            ..Default::default()
        };
        (detail, vec![song])
    };

    append_recommendation(&main_window, &state_manager, make_item("Ext", "ext.a"));
    append_recommendation(
        &main_window,
        &state_manager,
        make_item("Taste Explorer", PROVIDER_KEY_TASTE_EXPLORER),
    );

    let tabs = main_window
        .global::<ExplorePageProps>()
        .get_provider_recommendations();
    let first = tabs.row_data(0).unwrap();
    assert_eq!(
        first.provider_extension.as_str(),
        PROVIDER_KEY_TASTE_EXPLORER
    );
    assert!(first.is_builtin);
    assert!(first.songs.row_data(0).unwrap().extension.is_empty());
    assert_eq!(
        tabs.row_data(1).unwrap().provider_extension.as_str(),
        "ext.a"
    );
}
