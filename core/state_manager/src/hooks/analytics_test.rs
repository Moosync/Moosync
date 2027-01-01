use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use extensions_proto::moosync::types::{LoadingEvent, player_event::Event as ProtoPlayerEvent};
use player::PlayerHandler;
use songs_proto::{
    duration_proto::google::protobuf::Duration as ProtoDuration,
    moosync::types::{AnalyticsQueryOptions, InnerSong, PlaybackSource, Song},
};
use tempdir::TempDir;
#[cfg(target_os = "android")]
use types::android::AndroidJNIContext;
use types::plugin::PluginContext;

use super::{
    Hook,
    analytics::{AnalyticsHook, AnalyticsSession, SessionIdTracker},
};
use crate::StateManager;

#[tracing::instrument(level = "debug", skip_all)]
fn make_session(song: Song, started_at: i64, is_playing: bool, now: Instant) -> AnalyticsSession {
    AnalyticsSession::new_with_context(
        song,
        started_at,
        is_playing,
        now,
        PlaybackSource::Unknown,
        None,
        false,
    )
}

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
    let mut session = make_session(make_song("s1", 100), 1000, true, start);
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
    let mut session = make_session(make_song("s2", 200), 1000, true, start);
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
    let mut session = make_session(make_song("s3", 200), 1000, true, start);
    session.pause(start + Duration::from_secs(30));
    session.resume(start + Duration::from_secs(100));
    let end = start + Duration::from_secs(110);

    let (listened, completed, skipped) = session.finalize(end);
    assert!((listened - 40.0).abs() < 0.01);
    assert!(!completed);
    assert!(!skipped);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_analytics_session_force_skipped_overrides_play_time() {
    let start = Instant::now();
    let mut session = make_session(make_song("s4", 100), 1000, true, start);
    session.mark_skipped();
    let end = start + Duration::from_secs(80);

    let (listened, completed, skipped) = session.finalize(end);

    assert!((listened - 80.0).abs() < 0.01);
    assert!(!completed);
    assert!(skipped);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_analytics_session_split_for_replay_keeps_origin_and_restarts() {
    let start = Instant::now();
    let mut session = make_session(make_song("s5", 100), 1000, true, start);
    session.source = PlaybackSource::Search;

    let finished = session.split_for_replay(true, start + Duration::from_secs(70), 1070);
    let (listened, completed, _) = finished.unwrap().finalize(start + Duration::from_secs(90));
    assert!((listened - 70.0).abs() < 0.01);
    assert!(completed);
    assert!(session.replayed);
    assert_eq!(session.source, PlaybackSource::Search);
    assert_eq!(session.started_at, 1070);

    let too_short = session.split_for_replay(true, start + Duration::from_secs(72), 1072);
    assert!(too_short.is_none());
    assert!(session.replayed);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_session_id_tracker_persists_and_bumps_after_gap() {
    let mut tracker = SessionIdTracker::from_latest(Some((7, 10_000)));

    let same_session = tracker.next_for_timestamp(10_500);
    let bumped_session = tracker.next_for_timestamp(12_400);

    assert_eq!(same_session, 7);
    assert_eq!(bumped_session, 8);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_analytics_session_replay_seek_back_and_autoplay_seed_guard() {
    let start = Instant::now();
    let mut session = make_session(make_song("s4", 120), 1000, false, start);
    session.resume(start);

    let too_early_seed = session.take_autoplay_seed_if_ready(start + Duration::from_secs(10));
    let qualified_seed = session.take_autoplay_seed_if_ready(start + Duration::from_secs(15));
    let duplicate_seed = session.take_autoplay_seed_if_ready(start + Duration::from_secs(35));
    let early_seek_replay =
        session.handle_seek(Duration::from_secs(2), start + Duration::from_secs(20));
    let qualified_seek_replay =
        session.handle_seek(Duration::from_secs(2), start + Duration::from_secs(35));
    let immediate_second_seek =
        session.handle_seek(Duration::from_secs(1), start + Duration::from_secs(40));

    assert!(too_early_seed.is_none());
    assert!(qualified_seed.is_some());
    assert!(duplicate_seed.is_none());
    assert!(!early_seek_replay);
    assert!(qualified_seek_replay);
    assert!(!immediate_second_seek);
    assert!(session.replayed);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_analytics_session_autoplay_seed_triggers_at_30_percent_for_short_track() {
    let start = Instant::now();
    let mut session = make_session(make_song("short", 20), 1000, true, start);

    let before_ratio = session.take_autoplay_seed_if_ready(start + Duration::from_secs(5));
    let at_ratio = session.take_autoplay_seed_if_ready(start + Duration::from_secs(6));

    assert!(before_ratio.is_none());
    assert!(at_ratio.is_some());
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_analytics_hook_end_to_end_metadata_update_does_not_split_session() {
    let temp_dir = TempDir::new("analytics_hook_e2e").unwrap();
    let dir = temp_dir.path().to_path_buf();
    let state_manager = StateManager::new_with_context(PluginContext {
        data_dir: dir.clone(),
        cache_dir: dir.clone(),
        tmp_dir: dir,
        #[cfg(target_os = "android")]
        android_context: AndroidJNIContext::default(),
    })
    .unwrap();
    let hook = AnalyticsHook::new();
    hook.on_startup(&state_manager).await.unwrap();
    let player_handler = state_manager.plugins.get::<PlayerHandler>();
    let song = Song {
        song: Some(InnerSong {
            id: Some("e2e_song_1".to_string()),
            title: Some("Original Title".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    player_handler
        .player_data
        .clear_and_set_with_origin(vec![song.clone()], PlaybackSource::Explore);
    player_handler
        .player_data
        .on_song_changed
        .emit(Some(song.clone()));
    player_handler
        .player_data
        .emit_player_event(ProtoPlayerEvent::Loading(LoadingEvent {}));
    player_handler
        .player_data
        .emit_player_event(ProtoPlayerEvent::Play(true));

    let mut updated = song.clone();
    updated.song.as_mut().unwrap().title = Some("Resolved Title".to_string());
    updated.song.as_mut().unwrap().duration = Some(ProtoDuration {
        seconds: 180,
        nanos: 0,
    });
    player_handler.player_data.update_song_in_queue(&updated);
    player_handler
        .player_data
        .emit_player_event(ProtoPlayerEvent::Ended(String::new()));
    hook.on_exit(&state_manager).await.unwrap();

    let history = state_manager
        .get_database()
        .get_listening_history(AnalyticsQueryOptions::default())
        .await
        .unwrap();

    assert_eq!(history.total_count, 1);
    assert_eq!(history.entries[0].song_id, "e2e_song_1");
    assert_eq!(history.entries[0].source, PlaybackSource::Explore as i32);
    assert!(history.entries[0].completed);
    assert!(history.entries[0].session_id.is_some());
    assert_eq!(
        history.entries[0]
            .song
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|inner| inner.title.as_deref()),
        Some("Resolved Title")
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_rotate_session_marks_same_song_restart_as_replayed() {
    let start = Instant::now();
    let song = make_song("repeat_1", 120);
    let session_lock = Mutex::new(Some(make_session(song.clone(), 1_000, true, start)));
    let tracker_lock = Mutex::new(SessionIdTracker::from_latest(Some((3, 1_000))));

    let previous = AnalyticsHook::rotate_session(
        &session_lock,
        &tracker_lock,
        Some(song),
        PlaybackSource::Manual,
        start + Duration::from_secs(5),
        1_005,
    );

    let current = session_lock.lock().unwrap().clone().unwrap();
    assert!(previous.is_some());
    assert!(current.replayed);
    assert_eq!(current.session_id, Some(3));
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_apply_player_event_pauses_resumes_and_emits_seed_on_ended() {
    let start = Instant::now();
    let mut session = make_session(make_song("ev_1", 100), 1_000, false, start);

    let on_play =
        AnalyticsHook::apply_player_event(&mut session, ProtoPlayerEvent::Play(true), start);
    let on_pause = AnalyticsHook::apply_player_event(
        &mut session,
        ProtoPlayerEvent::Pause(true),
        start + Duration::from_secs(4),
    );
    let on_ended = AnalyticsHook::apply_player_event(
        &mut session,
        ProtoPlayerEvent::Ended(String::new()),
        start + Duration::from_secs(10),
    );

    assert!(on_play.is_none());
    assert!(on_pause.is_none());
    assert!(on_ended.is_some());
    assert!(session.ended);
    assert!((session.accumulated_play_time - 4.0).abs() < 0.01);
}
