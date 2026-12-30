use std::{collections::HashSet, fs};

use rstest::rstest;
use songs_proto::moosync::types::{
    AnalyticsQueryOptions, AnalyticsSortBy, Artist, Genre, InnerSong, Song,
};
use tempdir::TempDir;
use tracing_test::traced_test;

use crate::analytics_aggregation::{
    FilteredSongMetricRow, aggregate_top_artists, aggregate_top_genres, completion_rate,
    is_rediscover_song_playable, max_timestamp, paginate,
};

#[tracing::instrument(level = "debug", skip_all)]
fn make_metric_row(
    song: Song,
    play_count: i64,
    play_time: f64,
    affinity_score: f64,
    song_extension: Option<&str>,
) -> FilteredSongMetricRow {
    FilteredSongMetricRow {
        play_count,
        play_time,
        skip_count: 0,
        complete_count: play_count,
        last_played_at: Some(1_700_000_000),
        playlist_add_count: 1,
        replay_count: 0,
        affinity_score,
        song_extension: song_extension.map(ToString::to_string),
        song,
    }
}

#[rstest]
#[case(0, 0, 0.0)]
#[case(3, 4, 0.75)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_completion_rate(#[case] complete: i64, #[case] plays: i64, #[case] expected: f64) {
    let rate = completion_rate(complete, plays);

    assert!((rate - expected).abs() < f64::EPSILON);
}

#[rstest]
#[case(None, None, None)]
#[case(Some(10), None, Some(10))]
#[case(None, Some(20), Some(20))]
#[case(Some(10), Some(25), Some(25))]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_max_timestamp(
    #[case] left: Option<i64>,
    #[case] right: Option<i64>,
    #[case] expected: Option<i64>,
) {
    let result = max_timestamp(left, right);

    assert_eq!(result, expected);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_paginate_returns_slice_and_next_token() {
    let options = AnalyticsQueryOptions {
        limit: Some(2),
        page_token: Some("1".to_string()),
        ..Default::default()
    };

    let (page, next_token, total) = paginate(vec![10, 20, 30, 40], &options);

    assert_eq!(page, vec![20, 30]);
    assert_eq!(next_token.as_deref(), Some("3"));
    assert_eq!(total, 4);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_aggregate_top_artists_merges_cross_provider_and_picks_preferred_extension() {
    let local_song = Song {
        artists: vec![Artist {
            artist_id: Some("local_a".to_string()),
            artist_name: Some("Daft Punk".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let ext_song = Song {
        artists: vec![
            Artist {
                artist_id: Some("ext:dp".to_string()),
                artist_name: Some("  daft   punk ".to_string()),
                extension: Some("ext.music".to_string()),
                ..Default::default()
            },
            Artist {
                artist_id: Some("ext:dp_dup".to_string()),
                artist_name: Some("DAFT PUNK".to_string()),
                extension: Some("ext.music".to_string()),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let rows = vec![
        make_metric_row(local_song, 3, 600.0, 5.0, None),
        make_metric_row(ext_song, 2, 200.0, 4.0, Some("ext.music")),
    ];
    let options = AnalyticsQueryOptions {
        extension: Some("ext.music".to_string()),
        sort_by: Some(AnalyticsSortBy::Affinity as i32),
        ..Default::default()
    };

    let (artists, next_token, total) = aggregate_top_artists(&rows, &options);

    assert_eq!(total, 1);
    assert!(next_token.is_none());
    assert_eq!(artists[0].artist_id, "ext:dp");
    assert_eq!(artists[0].play_count, 5);
    assert!((artists[0].play_time - 800.0).abs() < f64::EPSILON);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_aggregate_top_genres_merges_normalized_slugs() {
    let song_a = Song {
        genre: vec![Genre {
            genre_id: Some("g1".to_string()),
            genre_name: Some("Hip-Hop".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let song_b = Song {
        genre: vec![Genre {
            genre_id: Some("g2".to_string()),
            genre_name: Some("hip hop".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let rows = vec![
        make_metric_row(song_a, 2, 300.0, 3.0, None),
        make_metric_row(song_b, 1, 100.0, 2.0, None),
    ];

    let (genres, _, total) = aggregate_top_genres(&rows, &AnalyticsQueryOptions::default());

    assert_eq!(total, 1);
    assert_eq!(genres[0].genre_id, "g1");
    assert_eq!(genres[0].play_count, 3);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_rediscover_song_playable_checks_extensions_and_local_paths() {
    let tmp = TempDir::new("rediscover_playable").unwrap();
    let existing_file = tmp.path().join("track.mp3");
    fs::write(&existing_file, b"audio").unwrap();

    let ext_song = Song {
        song: Some(InnerSong {
            extension: Some("ext.live".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let local_existing = Song {
        song: Some(InnerSong {
            path: Some(existing_file.to_string_lossy().to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let local_missing = Song {
        song: Some(InnerSong {
            path: Some(tmp.path().join("missing.mp3").to_string_lossy().to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let content_uri = Song {
        song: Some(InnerSong {
            path: Some("content://media/external/audio/1".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let active = HashSet::from(["ext.live".to_string()]);
    let empty = HashSet::new();

    assert!(is_rediscover_song_playable(&ext_song, &active));
    assert!(!is_rediscover_song_playable(&ext_song, &empty));
    assert!(is_rediscover_song_playable(&local_existing, &empty));
    assert!(!is_rediscover_song_playable(&local_missing, &empty));
    assert!(is_rediscover_song_playable(&content_uri, &empty));
}
