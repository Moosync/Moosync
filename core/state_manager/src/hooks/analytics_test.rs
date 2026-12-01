use std::time::{Duration, Instant};

use songs_proto::{
    duration_proto::google::protobuf::Duration as ProtoDuration,
    moosync::types::{InnerSong, Song},
};

use super::analytics::AnalyticsSession;

fn make_song(id: &str, duration_secs: i64) -> Song {
    Song {
        song: Some(InnerSong {
            id: Some(id.to_string()),
            duration: Some(ProtoDuration {
                seconds: duration_secs,
                nanos: 0,
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_analytics_session_completed_at_60_percent() {
    let start = Instant::now();
    let mut session = AnalyticsSession::new(make_song("s1", 100), 1000, true, start);
    let end = start + Duration::from_secs(60);

    let (listened, completed, skipped) = session.finalize(end);
    assert!((listened - 60.0).abs() < 0.01);
    assert!(completed);
    assert!(!skipped);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_analytics_session_skipped_under_15_seconds() {
    let start = Instant::now();
    let mut session = AnalyticsSession::new(make_song("s2", 200), 1000, true, start);
    let end = start + Duration::from_secs(10);

    let (listened, completed, skipped) = session.finalize(end);
    assert!((listened - 10.0).abs() < 0.01);
    assert!(!completed);
    assert!(skipped);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_analytics_session_neither_skipped_nor_completed_between_15s_and_60_percent() {
    let start = Instant::now();
    let mut session = AnalyticsSession::new(make_song("s3", 200), 1000, true, start);
    session.pause(start + Duration::from_secs(30));
    session.resume(start + Duration::from_secs(100));
    let end = start + Duration::from_secs(110);

    let (listened, completed, skipped) = session.finalize(end);
    assert!((listened - 40.0).abs() < 0.01);
    assert!(!completed);
    assert!(!skipped);
}
