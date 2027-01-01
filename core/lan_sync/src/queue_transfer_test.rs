use songs_proto::moosync::types::{InnerSong, PlaybackUrl, Song};

use crate::{
    protocol::QueuePayload,
    queue_transfer::{remap_index, strip_cached_playback_url},
};

#[test]
fn current_song_keeps_its_place_among_kept_songs() {
    assert_eq!(remap_index(&[true, false, true, true], 2), Some(1));
    assert_eq!(remap_index(&[true, true, true], 0), Some(0));
}

#[test]
fn missing_current_song_moves_to_next_playable() {
    assert_eq!(remap_index(&[true, false, true], 1), Some(1));
    assert_eq!(remap_index(&[true, true, false], 2), Some(1));
}

#[test]
fn nothing_playable_returns_none() {
    assert_eq!(remap_index(&[false, false], 0), None);
    assert_eq!(remap_index(&[], 0), None);
}

#[test]
fn strip_cached_playback_url_clears_playback_url() {
    let song = Song {
        song: Some(InnerSong {
            id: Some("song-1".to_string()),
            playback_url: Some(PlaybackUrl {
                url: "https://example.com/cached.mp3".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };

    let stripped = strip_cached_playback_url(song);
    assert!(stripped.song.unwrap().playback_url.is_none());
}

#[test]
fn queue_payload_deserializes_without_autoplay_songs() {
    let json = r#"{
        "songs": [],
        "current_idx": 0,
        "position_ms": 1234,
        "is_playing": true,
        "repeat_mode": 0
    }"#;
    let payload: QueuePayload = serde_json::from_str(json).expect("deserialize QueuePayload");
    assert!(payload.autoplay_songs.is_empty());
    assert_eq!(payload.position_ms, 1234);
    assert!(payload.is_playing);
}
