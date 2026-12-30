use std::collections::{HashMap, HashSet};

use rstest::rstest;
use songs_proto::moosync::types::{Artist, InnerSong, PlaybackSource, Song};
use tracing_test::traced_test;

use crate::{
    prelude::SongsExt,
    recommendations::{
        DEFAULT_MAX_PER_ARTIST, RecommendationBlender, blend_recommendations, normalize_genre_key,
        normalize_metadata_text, playback_source_from_str, playback_source_to_str,
        song_primary_artist_norm, song_title_artist_key,
    },
};

#[tracing::instrument(level = "debug", skip_all)]
fn make_song(id: &str, title: &str, artist: Option<&str>, extension: Option<&str>) -> Song {
    Song {
        song: Some(InnerSong {
            id: Some(id.to_string()),
            title: Some(title.to_string()),
            extension: extension.map(ToString::to_string),
            ..Default::default()
        }),
        artists: artist
            .map(|name| {
                vec![Artist {
                    artist_name: Some(name.to_string()),
                    ..Default::default()
                }]
            })
            .unwrap_or_default(),
        ..Default::default()
    }
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_normalize_metadata_and_genre_keys() {
    let text = normalize_metadata_text("  The   Beatles \t ");
    let genre_dash = normalize_genre_key("Hip-Hop");
    let genre_space = normalize_genre_key("  hip   hop ");
    let genre_slash = normalize_genre_key("R&B/Soul");

    assert_eq!(text, "the beatles");
    assert_eq!(genre_dash, "hip hop");
    assert_eq!(genre_space, "hip hop");
    assert_eq!(genre_slash, "r&b soul");
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_song_title_artist_key_ignores_empty_title() {
    let untitled = make_song("id1", "   ", None, None);
    let titled_no_artist = make_song("id2", "Solo Track", None, None);
    let full = make_song("id3", "  Bohemian  Rhapsody ", Some("  Queen "), None);

    let key_untitled = song_title_artist_key(&untitled);
    let key_no_artist = song_title_artist_key(&titled_no_artist);
    let key_full = song_title_artist_key(&full);
    let primary_artist = song_primary_artist_norm(&full);

    assert_eq!(key_untitled, None);
    assert_eq!(key_no_artist.as_deref(), Some("solo track|"));
    assert_eq!(key_full.as_deref(), Some("bohemian rhapsody|queen"));
    assert_eq!(primary_artist, "queen");
}

#[rstest]
#[case(PlaybackSource::Unknown, "unknown")]
#[case(PlaybackSource::Manual, "manual")]
#[case(PlaybackSource::Playlist, "playlist")]
#[case(PlaybackSource::Album, "album")]
#[case(PlaybackSource::Artist, "artist")]
#[case(PlaybackSource::Search, "search")]
#[case(PlaybackSource::Explore, "explore")]
#[case(PlaybackSource::Autoplay, "autoplay")]
#[case(PlaybackSource::Queue, "queue")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_playback_source_round_trip(#[case] source: PlaybackSource, #[case] expected: &str) {
    let serialized = playback_source_to_str(source);
    let parsed = playback_source_from_str(serialized);

    assert_eq!(serialized, expected);
    assert_eq!(parsed, source);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_blend_recommendations_deduplicates_caps_and_interleaves() {
    let provider_a = vec![
        make_song("a:1", "Shared Song", Some("Artist S"), Some("a")),
        make_song("a:2", "Track A1", Some("Artist A"), Some("a")),
        make_song("a:3", "Track A2", Some("Artist A"), Some("a")),
        make_song("a:6", "Track A3", Some("Artist A"), Some("a")),
        make_song("a:4", "Excluded By Id", Some("Artist X"), Some("a")),
        make_song("a:5", "Track A5", Some("Artist B"), Some("a")),
    ];
    let provider_b = vec![
        make_song("b:1", "shared   song", Some("artist s"), Some("b")),
        make_song("b:2", "Excluded By Key", Some("Artist Y"), Some("b")),
        make_song("b:3", "Track B3", Some("Artist C"), Some("b")),
        make_song("b:4", "Track B4", Some("Artist D"), Some("b")),
    ];
    let excluded_ids = HashSet::from(["a:4".to_string()]);
    let excluded_keys = HashSet::from(["excluded by key|artist y".to_string(), "|".to_string()]);

    let blended = blend_recommendations(
        vec![provider_a, provider_b],
        excluded_ids,
        excluded_keys,
        DEFAULT_MAX_PER_ARTIST,
    );

    let ids: Vec<String> = blended
        .iter()
        .filter_map(|song| song.get_id().map(|id| id.into_owned()))
        .collect();
    assert!(!ids.contains(&"a:4".to_string()));
    assert!(!ids.contains(&"b:2".to_string()));
    let shared_count = blended
        .iter()
        .filter(|song| song_title_artist_key(song).as_deref() == Some("shared song|artist s"))
        .count();
    assert_eq!(shared_count, 1);

    let mut artist_counts: HashMap<String, usize> = HashMap::new();
    for song in &blended {
        let artist = song_primary_artist_norm(song);
        *artist_counts.entry(artist).or_insert(0) += 1;
    }
    assert!(
        artist_counts
            .values()
            .all(|&count| count <= DEFAULT_MAX_PER_ARTIST)
    );
    assert_eq!(artist_counts.get("artist a").copied(), Some(2));
    assert_eq!(blended.len(), 6);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_streaming_blender_preserves_order_and_dedups_across_batches() {
    let mut blender = RecommendationBlender::new(HashSet::new(), HashSet::new(), 2);
    let batch1 = vec![
        make_song("a:1", "First", Some("Artist 1"), Some("a")),
        make_song("a:2", "Second", Some("Artist 1"), Some("a")),
    ];
    let batch2 = vec![
        make_song("b:1", "first", Some("artist 1"), Some("b")),
        make_song("b:2", "Third", Some("Artist 1"), Some("b")),
        make_song("b:3", "Fourth", Some("Artist 2"), Some("b")),
    ];

    let first_wave = blender.ingest_batch(batch1);
    let second_wave = blender.ingest_batch(batch2);

    assert_eq!(first_wave.len(), 2);
    assert_eq!(second_wave.len(), 1);
    assert_eq!(second_wave[0].get_id().as_deref(), Some("b:3"));
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_filter_ranked_preserves_order_and_applies_exclusions() {
    let make_ranked = |id: &str, artist: &str| Song {
        song: Some(InnerSong {
            id: Some(id.to_string()),
            title: Some(format!("Title {id}")),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some(artist.to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut blender =
        RecommendationBlender::new(HashSet::from(["dismissed".to_string()]), HashSet::new(), 2);

    let accepted = blender.filter_ranked(vec![
        make_ranked("a1", "Artist A"),
        make_ranked("dismissed", "Artist B"),
        make_ranked("a2", "Artist A"),
        make_ranked("a3", "Artist A"),
        make_ranked("c1", "Artist C"),
    ]);

    let ids: Vec<&str> = accepted
        .iter()
        .filter_map(|song| song.song.as_ref()?.id.as_deref())
        .collect();
    assert_eq!(ids, vec!["a1", "a2", "c1"]);
}
