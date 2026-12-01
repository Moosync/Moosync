use std::time::{Duration, Instant};

use songs_proto::moosync::types::{InnerSong, Song};

use super::scrobble::ScrobbleSession;

fn make_song(id: &str) -> Song {
    Song {
        song: Some(InnerSong {
            id: Some(id.to_string()),
            title: Some("Scrobble Track".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_scrobble_session_triggers_once_after_20_seconds() {
    let start = Instant::now();
    let mut session = ScrobbleSession::new(make_song("s1"), true, start);

    assert!(
        session
            .take_scrobble_if_ready(start + Duration::from_secs(19))
            .is_none()
    );

    session.pause(start + Duration::from_secs(15));
    session.resume(start + Duration::from_secs(50));

    let scrobbled = session.take_scrobble_if_ready(start + Duration::from_secs(56));
    assert!(scrobbled.is_some());
    assert!(
        session
            .take_scrobble_if_ready(start + Duration::from_secs(80))
            .is_none()
    );
}
