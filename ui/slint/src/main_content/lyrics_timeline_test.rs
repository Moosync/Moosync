use rstest::rstest;
use songs_proto::{
    duration_proto::google::protobuf::Duration as ProtoDuration,
    moosync::types::{LyricLine, Lyrics},
};
use tracing_test::traced_test;

use crate::main_content::lyrics_timeline::{
    LyricsTimeline, PreparedLyrics, TimelineSnapshot, compute_wakeup_delay_ms,
    ms_to_proto_duration, proto_duration_to_ms,
};

#[rstest]
#[case(0, -1, Some(1_000))]
#[case(999, -1, Some(1))]
#[case(1_000, 0, Some(2_000))]
#[case(2_500, 0, Some(500))]
#[case(3_000, 2, Some(2_000))]
#[case(5_000, 3, None)]
#[case(99_000, 3, None)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_evaluate_synced_positions(
    #[case] position_ms: i64,
    #[case] expected_index: i32,
    #[case] expected_delay_ms: Option<i64>,
) {
    let timeline = LyricsTimeline::new(vec![1_000, 3_000, 3_000, 5_000], true);

    let snapshot = timeline.evaluate(position_ms, 0);

    assert_eq!(
        snapshot,
        TimelineSnapshot {
            active_index: expected_index,
            next_transition_delay_ms: expected_delay_ms,
        }
    );
}

#[rstest]
#[case(vec![], true)]
#[case(vec![1_000, 2_000], false)]
#[case(vec![], false)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_evaluate_empty_and_unsynced(#[case] timestamps: Vec<i64>, #[case] is_synced: bool) {
    let timeline = LyricsTimeline::new(timestamps, is_synced);

    let snapshot = timeline.evaluate(1_500, 0);

    assert!(!timeline.is_synced_and_non_empty());
    assert_eq!(
        snapshot,
        TimelineSnapshot {
            active_index: -1,
            next_transition_delay_ms: None,
        }
    );
}

#[rstest]
#[case(500, -1_000, -1, Some(1_500))]
#[case(500, 1_500, 0, Some(1_000))]
#[case(i64::MAX, 10_000, 1, None)]
#[case(i64::MIN, -10_000, -1, Some(i64::MAX))]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_evaluate_offsets_and_saturation(
    #[case] position_ms: i64,
    #[case] offset_ms: i64,
    #[case] expected_index: i32,
    #[case] expected_delay_ms: Option<i64>,
) {
    let timeline = LyricsTimeline::new(vec![1_000, 3_000], true);

    let snapshot = timeline.evaluate(position_ms, offset_ms);

    assert_eq!(
        snapshot,
        TimelineSnapshot {
            active_index: expected_index,
            next_transition_delay_ms: expected_delay_ms,
        }
    );
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_prepare_lyrics_sorts_synced_and_preserves_plain() {
    let synced = Lyrics {
        is_synced: true,
        offset: Some(ProtoDuration {
            seconds: -1,
            nanos: -500_000_000,
        }),
        lines: vec![
            LyricLine {
                text: "Second".to_string(),
                time_ms: 3_000,
            },
            LyricLine {
                text: "First A".to_string(),
                time_ms: 1_000,
            },
            LyricLine {
                text: "First B".to_string(),
                time_ms: 1_000,
            },
        ],
    };
    let plain = Lyrics {
        is_synced: false,
        offset: None,
        lines: vec![
            LyricLine {
                text: "Line Z".to_string(),
                time_ms: 5_000,
            },
            LyricLine {
                text: "Line A".to_string(),
                time_ms: 1_000,
            },
        ],
    };

    let prepared_synced = PreparedLyrics::new(synced);
    let prepared_plain = PreparedLyrics::new(plain);

    assert_eq!(prepared_synced.offset_ms, -1_500);
    assert_eq!(prepared_synced.models.len(), 3);
    assert_eq!(prepared_synced.models[0].text.as_str(), "First A");
    assert_eq!(prepared_synced.models[1].text.as_str(), "First B");
    assert_eq!(prepared_synced.models[2].text.as_str(), "Second");
    assert_eq!(
        prepared_synced.timeline.evaluate(2_500, 0),
        TimelineSnapshot {
            active_index: 1,
            next_transition_delay_ms: Some(500),
        }
    );
    assert!(!prepared_plain.timeline.is_synced_and_non_empty());
    assert_eq!(prepared_plain.models[0].text.as_str(), "Line Z");
    assert_eq!(prepared_plain.models[1].text.as_str(), "Line A");
}

#[rstest]
#[case(1_250, 1, 250_000_000)]
#[case(0, 0, 0)]
#[case(-2_300, -2, -300_000_000)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_proto_duration_round_trip(
    #[case] ms: i64,
    #[case] expected_seconds: i64,
    #[case] expected_nanos: i32,
) {
    let proto = ms_to_proto_duration(ms);

    let decoded_ms = proto_duration_to_ms(&proto);

    assert_eq!(proto.seconds, expected_seconds);
    assert_eq!(proto.nanos, expected_nanos);
    assert_eq!(decoded_ms, ms);
}

#[rstest]
#[case(2_500, 0, 2_500)]
#[case(0, 0, 1)]
#[case(5, 1, 15)]
#[case(30, 1, 30)]
#[case(5, 2, 100)]
#[case(5, 3, 200)]
#[case(5, 4, 400)]
#[case(5, 5, 800)]
#[case(5, 6, 1_000)]
#[case(5, 10, 1_000)]
#[case(2_000, 3, 2_000)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_compute_wakeup_delay_ms(
    #[case] remaining_ms: i64,
    #[case] consecutive_stalls: u32,
    #[case] expected_delay_ms: u64,
) {
    let delay_ms = compute_wakeup_delay_ms(remaining_ms, consecutive_stalls);

    assert_eq!(delay_ms, expected_delay_ms);
}
