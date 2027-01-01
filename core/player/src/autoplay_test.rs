use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use songs_proto::moosync::types::{Artist, InnerSong, PlaybackUrl, Song};
use types::prelude::SongsExt;

use crate::autoplay::{
    AutoplayHandler, AutoplayResolver, AutoplayState, DEFAULT_AUTOPLAY_REFILL_THRESHOLD,
    DEFAULT_AUTOPLAY_WEIGHT, DEFAULT_PLAY_HISTORY_LIMIT,
};

fn make_song(id: &str) -> Song {
    Song {
        song: Some(InnerSong {
            id: Some(id.to_string()),
            title: Some(format!("Song {}", id)),
            ..Default::default()
        }),
        ..Default::default()
    }
}

struct MockResolver {
    songs: Vec<Song>,
    calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl AutoplayResolver for MockResolver {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_recommendations(&self, _related_songs: Vec<Song>) -> Vec<Song> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.songs.clone()
    }
}

struct RecordingResolver {
    songs: Vec<Song>,
    calls: Arc<Mutex<Vec<Vec<Song>>>>,
}

#[async_trait::async_trait]
impl AutoplayResolver for RecordingResolver {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_recommendations(&self, related_songs: Vec<Song>) -> Vec<Song> {
        self.calls.lock().unwrap().push(related_songs);
        self.songs.clone()
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn first_id(handler: &AutoplayHandler) -> Option<String> {
    handler
        .peek_first()
        .and_then(|song| song.get_id().map(|id| id.into_owned()))
}

#[test]
fn test_autoplay_state_defaults() {
    let state = AutoplayState::new();

    assert!(state.is_enabled());
    assert_eq!(state.weight(), DEFAULT_AUTOPLAY_WEIGHT);
    assert_eq!(state.queue_len(), 0);
    assert!(state.queue().is_empty());
    assert!(state.history_songs().is_empty());
}

#[test]
fn test_set_enabled_clears_queue_when_disabled() {
    let mut state = AutoplayState::new();
    state.append_queue(vec![make_song("1"), make_song("2")], &HashSet::new());

    let cleared = state.set_enabled(false);
    assert!(!state.is_enabled());
    let cleared_again = state.set_enabled(false);
    let reenabled = state.set_enabled(true);

    assert!(cleared);
    assert!(!cleared_again);
    assert!(!reenabled);
    assert!(state.is_enabled());
    assert_eq!(state.queue_len(), 0);
}

#[test]
fn test_set_weight_clamps_to_100() {
    let mut state = AutoplayState::new();

    state.set_weight(0);
    assert_eq!(state.weight(), 0);

    state.set_weight(75);
    assert_eq!(state.weight(), 75);

    state.set_weight(150);
    assert_eq!(state.weight(), 100);
}

#[test]
fn test_record_history_deduplicates_and_caps_at_limit() {
    let mut state = AutoplayState::new();

    for i in 0..20 {
        state.record_history(make_song(&i.to_string()), DEFAULT_PLAY_HISTORY_LIMIT);
    }
    state.record_history(make_song("19"), DEFAULT_PLAY_HISTORY_LIMIT);
    state.record_history(make_song("10"), DEFAULT_PLAY_HISTORY_LIMIT);

    let history = state.history_songs();
    assert_eq!(history.len(), DEFAULT_PLAY_HISTORY_LIMIT);
    assert_eq!(history.first().unwrap().get_id().as_deref(), Some("5"));
    assert_eq!(history.last().unwrap().get_id().as_deref(), Some("10"));

    state.record_history(make_song("0"), DEFAULT_PLAY_HISTORY_LIMIT);
    let history_after = state.history_songs();
    assert_eq!(history_after.len(), DEFAULT_PLAY_HISTORY_LIMIT);
    assert_eq!(
        history_after.first().unwrap().get_id().as_deref(),
        Some("6")
    );
    assert_eq!(history_after.last().unwrap().get_id().as_deref(), Some("0"));
}

#[test]
fn test_record_history_zero_limit_is_noop() {
    let mut state = AutoplayState::new();

    state.record_history(make_song("1"), 0);

    assert!(state.history_songs().is_empty());
}

#[test]
fn test_append_queue_excludes_and_deduplicates() {
    let mut state = AutoplayState::new();
    let exclude = HashSet::from(["2".to_string()]);

    let added1 = state.append_queue(
        vec![make_song("1"), make_song("2"), make_song("1")],
        &exclude,
    );
    let added2 = state.append_queue(vec![make_song("1"), make_song("3")], &exclude);

    let ids: Vec<String> = state
        .queue()
        .iter()
        .filter_map(|s| s.get_id().map(|id| id.into_owned()))
        .collect();
    assert_eq!(added1, 1);
    assert_eq!(added2, 1);
    assert_eq!(ids, vec!["1", "3"]);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_take_first_removes_and_returns_front_song() {
    let mut state = AutoplayState::new();
    assert!(state.take_first().is_none());
    state.append_queue(
        vec![make_song("1"), make_song("2"), make_song("3")],
        &HashSet::new(),
    );

    let first = state.take_first();
    let second = state.take_first();
    let third = state.take_first();
    let empty = state.take_first();

    assert_eq!(first.unwrap().get_id().as_deref(), Some("1"));
    assert_eq!(second.unwrap().get_id().as_deref(), Some("2"));
    assert_eq!(third.unwrap().get_id().as_deref(), Some("3"));
    assert!(empty.is_none());
    assert!(state.queue().is_empty());
}

#[test]
fn test_take_at() {
    let mut state = AutoplayState::new();
    state.append_queue(
        vec![make_song("a"), make_song("b"), make_song("c")],
        &HashSet::new(),
    );

    let taken = state.take_at(1);
    assert_eq!(taken.unwrap().get_id().as_deref(), Some("b"));
    assert!(state.take_at(10).is_none());

    let remaining: Vec<String> = state
        .queue()
        .iter()
        .filter_map(|s| s.get_id().map(|id| id.into_owned()))
        .collect();
    assert_eq!(remaining, vec!["a", "c"]);
}

#[test]
fn test_should_pick_autoplay_respects_flags_and_weights() {
    let mut state = AutoplayState::new();
    assert!(!state.should_pick_autoplay(true));

    state.append_queue(vec![make_song("1")], &HashSet::new());

    state.set_weight(0);
    assert!(!state.should_pick_autoplay(false));
    assert!(state.should_pick_autoplay(true));

    state.set_weight(100);
    assert!(state.should_pick_autoplay(false));

    state.set_enabled(false);
    assert!(!state.should_pick_autoplay(true));
}

#[tokio::test]
async fn test_autoplay_handler_refill_threshold_on_pop() {
    let handler = AutoplayHandler::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let batch: Vec<Song> = (0..11).map(|i| make_song(&format!("r{}", i))).collect();
    handler.set_resolver(Arc::new(MockResolver {
        songs: batch,
        calls: Arc::clone(&calls),
    }));
    handler.set_weight(100);

    handler.record_and_maybe_fetch(make_song("s1"), HashSet::from(["s1".to_string()]));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(handler.get_queue().len(), 11);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    assert!(handler.take_at(0, HashSet::new()).is_some());
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(handler.get_queue().len(), DEFAULT_AUTOPLAY_REFILL_THRESHOLD);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    assert!(handler.take_next(false, HashSet::new()).is_some());
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn test_autoplay_move_item() {
    let handler = AutoplayHandler::new();
    let calls = Arc::new(AtomicUsize::new(0));
    handler.set_resolver(Arc::new(MockResolver {
        songs: vec![make_song("a"), make_song("b"), make_song("c")],
        calls,
    }));
    handler.set_weight(100);
    handler.record_and_maybe_fetch(make_song("seed"), HashSet::from(["seed".to_string()]));
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    assert!(handler.move_item(0, 2));
    let ids: Vec<String> = handler
        .get_queue()
        .into_iter()
        .filter_map(|s| s.get_id().map(|id| id.into_owned()))
        .collect();
    assert_eq!(ids, vec!["b", "c", "a"]);

    assert!(!handler.move_item(1, 1));
    assert!(!handler.move_item(5, 0));
}

#[test]
fn test_autoplay_state_and_handler_new_with_queue() {
    let initial = vec![make_song("a1"), make_song("a2")];

    let state = AutoplayState::new_with_queue(initial.clone());
    let handler = AutoplayHandler::new_with_queue(initial);

    assert_eq!(state.queue_len(), 2);
    assert_eq!(
        state
            .queue()
            .into_iter()
            .filter_map(|s| s.get_id().map(|id| id.into_owned()))
            .collect::<Vec<_>>(),
        vec!["a1", "a2"]
    );
    assert_eq!(
        handler
            .get_queue()
            .into_iter()
            .filter_map(|s| s.get_id().map(|id| id.into_owned()))
            .collect::<Vec<_>>(),
        vec!["a1", "a2"]
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_autoplay_peek_first_and_take_by_id() {
    let handler = AutoplayHandler::new_with_queue(vec![make_song("a1"), make_song("a2")]);
    handler.set_weight(100);

    let peeked = handler.peek_next(false).unwrap();
    let peeked_id = peeked.get_id().unwrap().into_owned();
    assert_eq!(peeked_id, "a1");
    let first_before = handler.peek_first();
    let taken = handler.take_by_id(&peeked_id, HashSet::new());
    let first_after = handler.peek_first();

    assert_eq!(peeked_id, "a1");
    assert_eq!(first_before.unwrap().get_id().as_deref(), Some("a1"));
    assert_eq!(taken.unwrap().get_id().as_deref(), Some("a1"));
    assert_eq!(first_after.unwrap().get_id().as_deref(), Some("a2"));
    assert_eq!(handler.get_queue().len(), 1);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_autoplay_take_next_follows_queue_order() {
    let handler =
        AutoplayHandler::new_with_queue(vec![make_song("a1"), make_song("a2"), make_song("a3")]);

    assert_eq!(first_id(&handler).as_deref(), Some("a1"));
    assert_ne!(first_id(&handler).as_deref(), Some("a2"));

    assert_eq!(
        handler
            .take_next(true, HashSet::new())
            .unwrap()
            .get_id()
            .as_deref(),
        Some("a1")
    );
    assert_eq!(first_id(&handler).as_deref(), Some("a2"));
    assert_eq!(
        handler
            .take_next(true, HashSet::new())
            .unwrap()
            .get_id()
            .as_deref(),
        Some("a2")
    );
    assert_eq!(first_id(&handler).as_deref(), Some("a3"));
    assert_eq!(
        handler
            .take_next(true, HashSet::new())
            .unwrap()
            .get_id()
            .as_deref(),
        Some("a3")
    );
    assert_ne!(first_id(&handler).as_deref(), Some("a3"));
    assert!(handler.take_next(true, HashSet::new()).is_none());
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_autoplay_recalculate_for_queue_replaces_queue() {
    let handler = AutoplayHandler::new_with_queue(vec![make_song("old_1")]);
    let calls = Arc::new(AtomicUsize::new(0));
    handler.set_resolver(Arc::new(MockResolver {
        songs: vec![make_song("new_1"), make_song("new_2")],
        calls: Arc::clone(&calls),
    }));

    handler.recalculate_for_queue(
        vec![make_song("seed_1")],
        HashSet::from(["new_2".to_string()]),
    );
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let ids: Vec<String> = handler
        .get_queue()
        .into_iter()
        .filter_map(|s| s.get_id().map(|id| id.into_owned()))
        .collect();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(ids, vec!["new_1"]);
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_autoplay_recalculate_for_queue_keeps_queue_without_results() {
    let handler = AutoplayHandler::new_with_queue(vec![make_song("old_1")]);
    let calls = Arc::new(AtomicUsize::new(0));
    handler.set_resolver(Arc::new(MockResolver {
        songs: Vec::new(),
        calls: Arc::clone(&calls),
    }));

    handler.recalculate_for_queue(vec![make_song("seed_1")], HashSet::new());
    handler.recalculate_for_queue(Vec::new(), HashSet::new());
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(first_id(&handler).as_deref(), Some("old_1"));
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_autoplay_handler_remove_by_id() {
    let handler = AutoplayHandler::new_with_queue(vec![make_song("a1"), make_song("a2")]);

    handler.remove_by_id("a1");

    let ids: Vec<String> = handler
        .get_queue()
        .into_iter()
        .filter_map(|s| s.get_id().map(|id| id.into_owned()))
        .collect();
    assert_eq!(ids, vec!["a2"]);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_autoplay_upcoming_songs_to_prefetch_caps_at_15_and_respects_enabled() {
    let songs: Vec<Song> = (0..20).map(|i| make_song(&format!("a{i}"))).collect();
    let handler = AutoplayHandler::new_with_queue(songs);

    let upcoming = handler.upcoming_songs_to_prefetch();
    handler.set_enabled(false);
    let disabled_upcoming = handler.upcoming_songs_to_prefetch();

    assert_eq!(upcoming.len(), 15);
    assert_eq!(upcoming.first().unwrap().get_id().as_deref(), Some("a0"));
    assert_eq!(upcoming.last().unwrap().get_id().as_deref(), Some("a14"));
    assert!(disabled_upcoming.is_empty());
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_autoplay_update_prefetched_playback_url_updates_without_emitting() {
    let handler = AutoplayHandler::new_with_queue(vec![make_song("a1"), make_song("a2")]);
    let emitted = Arc::new(AtomicUsize::new(0));
    let emitted_clone = Arc::clone(&emitted);
    let _sub = handler.on_queue_updated.listen(move |_| {
        emitted_clone.fetch_add(1, Ordering::SeqCst);
    });
    let playback_url = PlaybackUrl {
        url: "https://example.com/a1.mp3".to_string(),
        cache_key: Some("apple_music:a1".to_string()),
        ..Default::default()
    };

    let updated = handler.update_prefetched_playback_url("a1", playback_url);
    let missing = handler.update_prefetched_playback_url(
        "nonexistent",
        PlaybackUrl {
            url: "https://example.com/x.mp3".to_string(),
            ..Default::default()
        },
    );

    assert!(updated);
    assert!(!missing);
    assert_eq!(emitted.load(Ordering::SeqCst), 0);
    assert_eq!(
        handler.get_queue()[0]
            .song
            .as_ref()
            .and_then(|s| s.playback_url.as_ref())
            .map(|pb| pb.url.as_str()),
        Some("https://example.com/a1.mp3")
    );
    assert!(
        handler.get_queue()[1]
            .song
            .as_ref()
            .and_then(|s| s.playback_url.as_ref())
            .is_none()
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_append_queue_deduplicates_by_normalized_title_and_artist() {
    let mut state = AutoplayState::new();
    let song_a = Song {
        song: Some(InnerSong {
            id: Some("sp:1".to_string()),
            title: Some("Midnight City".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("M83".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let song_b = Song {
        song: Some(InnerSong {
            id: Some("yt:9".to_string()),
            title: Some("  midnight   city ".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some(" m83 ".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };

    let added = state.append_queue(vec![song_a, song_b], &HashSet::new());

    assert_eq!(added, 1);
    assert_eq!(state.queue_len(), 1);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_autoplay_handler_remove_matching_removes_by_id_and_key_and_emits() {
    let song_a = Song {
        song: Some(InnerSong {
            id: Some("sp:1".to_string()),
            title: Some("Keep Me".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Artist A".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let song_b = Song {
        song: Some(InnerSong {
            id: Some("yt:2".to_string()),
            title: Some("Dismissed Track".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Artist B".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let handler = AutoplayHandler::new_with_queue(vec![song_a, song_b, make_song("id_match")]);
    let emitted = Arc::new(AtomicUsize::new(0));
    let emitted_clone = Arc::clone(&emitted);
    let _sub = handler.on_queue_updated.listen(move |_| {
        emitted_clone.fetch_add(1, Ordering::SeqCst);
    });

    let removed = handler.remove_matching(
        &HashSet::from(["id_match".to_string()]),
        &HashSet::from(["dismissed track|artist b".to_string()]),
    );

    assert_eq!(removed, 2);
    assert_eq!(emitted.load(Ordering::SeqCst), 1);
    assert_eq!(handler.get_queue().len(), 1);
    assert_eq!(handler.get_queue()[0].get_id().as_deref(), Some("sp:1"));
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_autoplay_recalculate_for_queue_uses_only_queued_songs_not_history() {
    let handler = AutoplayHandler::new_with_queue(vec![make_song("old_1")]);
    let calls = Arc::new(Mutex::new(Vec::new()));
    handler.set_resolver(Arc::new(RecordingResolver {
        songs: vec![make_song("new_1")],
        calls: Arc::clone(&calls),
    }));
    handler.seed_history(vec![make_song("h1"), make_song("h2"), make_song("h3")]);

    handler.recalculate_for_queue(
        vec![make_song("pokito")],
        HashSet::from(["pokito".to_string()]),
    );
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let recorded = calls.lock().unwrap();
    assert_eq!(recorded.len(), 1);
    let seed_ids: Vec<String> = recorded[0]
        .iter()
        .filter_map(|s| s.get_id().map(|id| id.into_owned()))
        .collect();
    assert_eq!(seed_ids, vec!["pokito"]);
    let queue_ids: Vec<String> = handler
        .get_queue()
        .into_iter()
        .filter_map(|s| s.get_id().map(|id| id.into_owned()))
        .collect();
    assert_eq!(queue_ids, vec!["new_1"]);
}
