use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use extensions_proto::moosync::types::player_event::Event;
use player_proto::moosync::types::{PlayerData, RepeatMode};
use songs_proto::moosync::types::{InnerSong, PlaybackSource, PlaybackUrl, Song};

use crate::{
    context::{DummyPersistContext, PersistContext},
    error::PlayerError,
    player_data_state::PlayerDataState,
};

struct RecordingPersistContext {
    initial: PlayerData,
    persisted_count: Arc<AtomicUsize>,
    last_persisted: Arc<Mutex<Option<PlayerData>>>,
}

impl PersistContext for RecordingPersistContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn persist(&self, player_data: &PlayerData) -> Result<(), PlayerError> {
        self.persisted_count.fetch_add(1, Ordering::SeqCst);
        *self.last_persisted.lock().unwrap() = Some(player_data.clone());
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn load(&self) -> Result<PlayerData, PlayerError> { Ok(self.initial.clone()) }
}

fn make_song(id: &str) -> Song {
    Song {
        song: Some(InnerSong {
            id: Some(id.to_string()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
fn test_player_data_state_clamps_out_of_bounds_idx_on_load() {
    let state = PlayerDataState::new(Box::new(RecordingPersistContext {
        initial: PlayerData {
            song_queue: vec![make_song("1")],
            current_idx: 5,
            ..Default::default()
        },
        persisted_count: Arc::new(AtomicUsize::new(0)),
        last_persisted: Arc::new(Mutex::new(None)),
    }));

    assert_eq!(state.get_current_idx(), 0);
}

#[test]
fn test_player_data_state_mutations_persist_and_emit() {
    let persisted_count = Arc::new(AtomicUsize::new(0));
    let last_persisted = Arc::new(Mutex::new(None));
    let state = PlayerDataState::new(Box::new(RecordingPersistContext {
        initial: PlayerData::default(),
        persisted_count: Arc::clone(&persisted_count),
        last_persisted: Arc::clone(&last_persisted),
    }));

    let queue_len = Arc::new(AtomicUsize::new(0));
    let queue_len_clone = Arc::clone(&queue_len);
    let _q_handle = state.on_queue_updated.listen(move |q| {
        queue_len_clone.store(q.len(), Ordering::SeqCst);
    });

    let repeat_seen = Arc::new(Mutex::new(None));
    let repeat_seen_clone = Arc::clone(&repeat_seen);
    let _r_handle = state.on_repeat_changed.listen(move |mode| {
        *repeat_seen_clone.lock().unwrap() = Some(mode);
    });

    let event_seen = Arc::new(AtomicUsize::new(0));
    let event_seen_clone = Arc::clone(&event_seen);
    let _e_handle = state.on_player_event.listen(move |_| {
        event_seen_clone.fetch_add(1, Ordering::SeqCst);
    });

    state.append_songs(vec![make_song("s1")]);
    state.set_repeat_mode(RepeatMode::RepeatInfinite);
    state.set_is_playing(true);
    state.emit_player_event(Event::Play(true));

    assert_eq!(queue_len.load(Ordering::SeqCst), 1);
    assert_eq!(
        *repeat_seen.lock().unwrap(),
        Some(RepeatMode::RepeatInfinite)
    );
    assert!(state.is_playing());
    assert_eq!(event_seen.load(Ordering::SeqCst), 1);
    assert_eq!(persisted_count.load(Ordering::SeqCst), 3);
    assert_eq!(
        last_persisted
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .song_queue
            .len(),
        1
    );
}

#[test]
fn test_player_data_state_dummy_persist() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    assert!(state.is_queue_empty());
    assert_eq!(state.queue_len(), 0);
}

#[test]
fn test_player_data_state_autoplay_queue_get_and_set_persists() {
    let persisted_count = Arc::new(AtomicUsize::new(0));
    let last_persisted = Arc::new(Mutex::new(None));
    let state = PlayerDataState::new(Box::new(RecordingPersistContext {
        initial: PlayerData {
            autoplay_queue: vec![make_song("a1")],
            ..Default::default()
        },
        persisted_count: Arc::clone(&persisted_count),
        last_persisted: Arc::clone(&last_persisted),
    }));

    assert_eq!(state.get_autoplay_queue().len(), 1);
    assert_eq!(
        state.get_autoplay_queue()[0]
            .song
            .as_ref()
            .and_then(|s| s.id.as_deref()),
        Some("a1")
    );

    state.set_autoplay_queue(vec![make_song("a2"), make_song("a3")]);

    assert_eq!(state.get_autoplay_queue().len(), 2);
    assert_eq!(persisted_count.load(Ordering::SeqCst), 1);
    assert_eq!(
        last_persisted
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .autoplay_queue
            .len(),
        2
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_update_prefetched_playback_url_updates_queue_and_autoplay_and_persists() {
    let persisted_count = Arc::new(AtomicUsize::new(0));
    let last_persisted = Arc::new(Mutex::new(None));
    let state = PlayerDataState::new(Box::new(RecordingPersistContext {
        initial: PlayerData {
            song_queue: vec![make_song("q1")],
            autoplay_queue: vec![make_song("a1")],
            ..Default::default()
        },
        persisted_count: Arc::clone(&persisted_count),
        last_persisted: Arc::clone(&last_persisted),
    }));
    let q_pb = PlaybackUrl {
        url: "https://example.com/q1.mp3".to_string(),
        ..Default::default()
    };
    let a_pb = PlaybackUrl {
        url: "https://example.com/a1.mp3".to_string(),
        ..Default::default()
    };

    state.update_prefetched_playback_url("q1", q_pb);
    state.update_prefetched_playback_url("a1", a_pb);

    assert_eq!(persisted_count.load(Ordering::SeqCst), 2);
    let persisted = last_persisted.lock().unwrap();
    let persisted = persisted.as_ref().unwrap();
    assert_eq!(
        persisted.song_queue[0]
            .song
            .as_ref()
            .and_then(|s| s.playback_url.as_ref())
            .map(|pb| pb.url.as_str()),
        Some("https://example.com/q1.mp3")
    );
    assert_eq!(
        persisted.autoplay_queue[0]
            .song
            .as_ref()
            .and_then(|s| s.playback_url.as_ref())
            .map(|pb| pb.url.as_str()),
        Some("https://example.com/a1.mp3")
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_update_song_in_queue_emits_metadata_updated_not_song_changed() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    state.clear_and_set(vec![make_song("q1")]);
    let changed_count = Arc::new(AtomicUsize::new(0));
    let metadata_count = Arc::new(AtomicUsize::new(0));
    let changed_clone = Arc::clone(&changed_count);
    let metadata_clone = Arc::clone(&metadata_count);
    let _c = state.on_song_changed.listen(move |_| {
        changed_clone.fetch_add(1, Ordering::SeqCst);
    });
    let _m = state.on_song_metadata_updated.listen(move |_| {
        metadata_clone.fetch_add(1, Ordering::SeqCst);
    });
    let mut updated = make_song("q1");
    updated.song.as_mut().unwrap().title = Some("Updated Title".to_string());

    state.update_song_in_queue(&updated);

    assert_eq!(changed_count.load(Ordering::SeqCst), 0);
    assert_eq!(metadata_count.load(Ordering::SeqCst), 1);
    assert_eq!(
        state.current_song().unwrap().song.unwrap().title.as_deref(),
        Some("Updated Title")
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_playback_sources_stay_synced_across_queue_mutations() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));

    state.clear_and_set_with_origin(vec![make_song("s1")], PlaybackSource::Playlist);
    state.append_songs_with_origin(vec![make_song("s2")], PlaybackSource::Search);
    state.insert_songs_next_with_origin(vec![make_song("s3")], PlaybackSource::Explore);
    state.promote_next_song_with_origin(make_song("s4"), PlaybackSource::Autoplay);

    assert_eq!(state.playback_source_at(0), PlaybackSource::Playlist);
    assert_eq!(state.current_playback_source(), PlaybackSource::Autoplay);
    assert_eq!(state.playback_source_at(2), PlaybackSource::Explore);
    assert_eq!(state.playback_source_at(3), PlaybackSource::Search);

    state.reorder(3, 0);
    assert_eq!(state.playback_source_at(0), PlaybackSource::Search);
    assert_eq!(state.current_playback_source(), PlaybackSource::Autoplay);

    state.remove_at_index(0);
    assert_eq!(state.current_playback_source(), PlaybackSource::Autoplay);

    state.clear_except_current();
    assert_eq!(state.queue_len(), 1);
    assert_eq!(state.current_playback_source(), PlaybackSource::Autoplay);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_queue_edited_fires_only_for_user_edits() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let edit_count = Arc::new(AtomicUsize::new(0));
    let edit_count_clone = Arc::clone(&edit_count);
    state.on_queue_edited.listen(move |()| {
        edit_count_clone.fetch_add(1, Ordering::SeqCst);
    });

    state.clear_and_set(vec![make_song("s1")]);
    state.append_songs(vec![make_song("s2")]);
    state.remove_at_index(1);
    assert_eq!(edit_count.load(Ordering::SeqCst), 3);

    state.promote_next_song_with_origin(make_song("s3"), PlaybackSource::Autoplay);
    state.reorder(1, 0);
    assert_eq!(edit_count.load(Ordering::SeqCst), 3);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_autoplay_seed_songs_skip_passed_and_autoplay_tracks() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let seed_ids = || -> Vec<String> {
        state
            .autoplay_seed_songs()
            .into_iter()
            .filter_map(|song| song.song.and_then(|inner| inner.id))
            .collect()
    };

    state.clear_and_set(vec![make_song("s1"), make_song("s2")]);
    assert_eq!(seed_ids(), vec!["s1", "s2"]);

    state.promote_next_song_with_origin(make_song("auto"), PlaybackSource::Autoplay);
    assert_eq!(seed_ids(), vec!["s2"]);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_autoplay_seed_songs_falls_back_to_active_autoplay_when_no_upcoming() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let seed_ids = || -> Vec<String> {
        state
            .autoplay_seed_songs()
            .into_iter()
            .filter_map(|song| song.song.and_then(|inner| inner.id))
            .collect()
    };

    assert!(seed_ids().is_empty());

    state.clear_and_set(vec![make_song("s1"), make_song("s2")]);
    state.promote_next_song_with_origin(make_song("auto"), PlaybackSource::Autoplay);
    assert_eq!(seed_ids(), vec!["s2"]);

    state.remove_at_index(2);
    assert_eq!(seed_ids(), vec!["auto"]);
}
