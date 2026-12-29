use prost::Message;
use rstest::rstest;
use songs_proto::moosync::types::{
    AnalyticsQueryOptions, AnalyticsSortBy, InnerSong, PlaybackSource, Song,
};
use tracing_test::traced_test;

use crate::analytics_query::{
    compute_next_page_token, decode_song, extract_song_extension, extract_song_id,
    extract_source_filters, parse_pagination, song_metrics_order_by,
};

#[rstest]
#[case(None, None, 50, 0)]
#[case(Some(0), Some("10"), 1, 10)]
#[case(Some(9999), Some("not_a_number"), 500, 0)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_pagination_clamps_bounds(
    #[case] limit: Option<u32>,
    #[case] page_token: Option<&str>,
    #[case] expected_limit: u32,
    #[case] expected_offset: u64,
) {
    let options = AnalyticsQueryOptions {
        limit,
        page_token: page_token.map(ToString::to_string),
        ..Default::default()
    };

    let (parsed_limit, parsed_offset) = parse_pagination(&options);

    assert_eq!(parsed_limit, expected_limit);
    assert_eq!(parsed_offset, expected_offset);
}

#[rstest]
#[case(0, 10, 25, Some("10"))]
#[case(20, 5, 25, None)]
#[case(25, 0, 25, None)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_compute_next_page_token(
    #[case] offset: u64,
    #[case] returned: usize,
    #[case] total_count: u64,
    #[case] expected: Option<&str>,
) {
    let token = compute_next_page_token(offset, returned, total_count);

    assert_eq!(token.as_deref(), expected);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_decode_song_handles_valid_empty_and_corrupt_bytes() {
    let original = Song {
        song: Some(InnerSong {
            id: Some("song_1".to_string()),
            title: Some("Track".to_string()),
            extension: Some("ext.a".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let encoded = original.encode_to_vec();

    let decoded = decode_song(Some(&encoded));
    let none_decoded = decode_song(None);
    let corrupt_decoded = decode_song(Some(&[0xff, 0xff, 0xff]));

    assert_eq!(decoded.as_ref().and_then(extract_song_id), Some("song_1"));
    assert_eq!(
        decoded.as_ref().and_then(extract_song_extension),
        Some("ext.a")
    );
    assert!(none_decoded.is_none());
    assert!(corrupt_decoded.is_none());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_extract_source_filters_ignores_unknown_variants() {
    let options = AnalyticsQueryOptions {
        sources: vec![
            PlaybackSource::Explore as i32,
            999,
            PlaybackSource::Autoplay as i32,
        ],
        ..Default::default()
    };

    let sources = extract_source_filters(&options);

    assert_eq!(sources, vec!["explore", "autoplay"]);
}

#[rstest]
#[case(Some(AnalyticsSortBy::PlayCount as i32), "m.play_count DESC")]
#[case(Some(AnalyticsSortBy::LastPlayed as i32), "COALESCE(m.last_played_at, 0) DESC")]
#[case(Some(AnalyticsSortBy::CompletionRate as i32), "m.complete_count AS REAL")]
#[case(Some(AnalyticsSortBy::Affinity as i32), "m.affinity_score DESC")]
#[case(None, "m.play_time DESC")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_song_metrics_order_by_clauses(#[case] sort_by: Option<i32>, #[case] expected_substr: &str) {
    let clause = song_metrics_order_by(sort_by);

    assert!(clause.contains(expected_substr));
}
