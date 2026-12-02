#[cfg(not(target_os = "android"))]
use std::thread;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use extensions_proto::moosync::types::{LoadingEvent, player_event::Event as PlayerEvent};
use rstest::rstest;
#[cfg(not(target_os = "android"))]
use slint::ComponentHandle;
use songs_proto::duration_proto::google::protobuf::Duration as ProtoDuration;
use tokio::{
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    time::{Instant, sleep, timeout},
};
use tracing_test::traced_test;

use crate::main_content::{
    lyrics_sync::{ActiveLyricSink, LyricsSyncCoordinator, PlaybackPositionSource},
    lyrics_timeline::LyricsTimeline,
};
#[cfg(not(target_os = "android"))]
use crate::{
    MainWindow,
    test_utils::{TestSlintSmContext, main_window, state_manager_fixture},
};

struct MockPositionSource {
    inner: Mutex<MockClockState>,
}

struct MockClockState {
    base_pos_ms: i64,
    started_at: Option<Instant>,
    is_playing: bool,
    frozen: bool,
}

impl MockPositionSource {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(position_ms: i64, is_playing: bool) -> Arc<Self> {
        let started_at = is_playing.then(Instant::now);
        Arc::new(Self {
            inner: Mutex::new(MockClockState {
                base_pos_ms: position_ms,
                started_at,
                is_playing,
                frozen: false,
            }),
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_playing(&self, playing: bool) {
        let mut guard = self.inner.lock().unwrap();
        let current = Self::read_locked(&guard);
        guard.base_pos_ms = current;
        guard.is_playing = playing;
        guard.started_at = playing.then(Instant::now);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_position_ms(&self, position_ms: i64) {
        let mut guard = self.inner.lock().unwrap();
        guard.base_pos_ms = position_ms;
        guard.started_at = guard.is_playing.then(Instant::now);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_frozen(&self, frozen: bool) {
        let mut guard = self.inner.lock().unwrap();
        if frozen && !guard.frozen {
            guard.base_pos_ms = Self::read_locked(&guard);
            guard.started_at = None;
        } else if !frozen && guard.frozen {
            guard.started_at = guard.is_playing.then(Instant::now);
        }
        guard.frozen = frozen;
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn read_locked(guard: &MockClockState) -> i64 {
        if guard.frozen || !guard.is_playing {
            return guard.base_pos_ms;
        }
        let Some(started_at) = guard.started_at else {
            return guard.base_pos_ms;
        };
        let elapsed_ms = Instant::now()
            .saturating_duration_since(started_at)
            .as_millis() as i64;
        guard.base_pos_ms.saturating_add(elapsed_ms)
    }
}

impl PlaybackPositionSource for MockPositionSource {
    #[tracing::instrument(level = "trace", skip_all)]
    fn current_position_ms(&self) -> Result<i64, String> {
        let guard = self.inner.lock().unwrap();
        Ok(Self::read_locked(&guard))
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn is_playing(&self) -> bool { self.inner.lock().unwrap().is_playing }
}

#[tracing::instrument(level = "debug", skip_all)]
fn make_recording_sink(
    alive: &Arc<AtomicBool>,
) -> (
    ActiveLyricSink,
    Arc<Mutex<Vec<i32>>>,
    UnboundedReceiver<i32>,
) {
    let emitted = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx): (UnboundedSender<i32>, UnboundedReceiver<i32>) = unbounded_channel();
    let emitted_clone = Arc::clone(&emitted);
    let alive_clone = Arc::clone(alive);
    let sink: ActiveLyricSink = Arc::new(move |index| {
        if !alive_clone.load(Ordering::Acquire) {
            return false;
        }
        emitted_clone.lock().unwrap().push(index);
        let _ = tx.send(index);
        true
    });
    (sink, emitted, rx)
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_single_shot_advances_at_exact_timestamps() {
    let source = MockPositionSource::new(0, true);
    let alive = Arc::new(AtomicBool::new(true));
    let (sink, emitted, mut rx) = make_recording_sink(&alive);
    let coordinator = LyricsSyncCoordinator::build(source.clone(), sink, None);
    coordinator.set_lyrics(LyricsTimeline::new(vec![50, 120, 190], true), 0);

    coordinator.set_visible(true);
    let first = timeout(Duration::from_millis(500), rx.recv()).await;
    let second = timeout(Duration::from_millis(500), rx.recv()).await;
    let third = timeout(Duration::from_millis(500), rx.recv()).await;
    let fourth = timeout(Duration::from_millis(500), rx.recv()).await;
    let extra = timeout(Duration::from_millis(60), rx.recv()).await;
    let recorded = emitted.lock().unwrap().clone();

    assert_eq!(first, Ok(Some(-1)));
    assert_eq!(second, Ok(Some(0)));
    assert_eq!(third, Ok(Some(1)));
    assert_eq!(fourth, Ok(Some(2)));
    assert!(extra.is_err());
    assert_eq!(recorded, vec![-1, 0, 1, 2]);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_hidden_coordinator_does_not_schedule_or_emit() {
    let source = MockPositionSource::new(0, true);
    let alive = Arc::new(AtomicBool::new(true));
    let (sink, emitted, mut rx) = make_recording_sink(&alive);
    let coordinator = LyricsSyncCoordinator::build(source.clone(), sink, None);
    let timeline = LyricsTimeline::new(vec![20, 100, 5_000], true);

    coordinator.set_lyrics(timeline, 0);
    sleep(Duration::from_millis(60)).await;
    let while_hidden = emitted.lock().unwrap().clone();
    source.set_position_ms(140);
    coordinator.set_visible(true);
    let on_show = timeout(Duration::from_millis(500), rx.recv()).await;
    coordinator.set_visible(false);
    source.set_position_ms(5_100);
    sleep(Duration::from_millis(60)).await;
    let after_hide = emitted.lock().unwrap().clone();

    assert!(while_hidden.is_empty());
    assert_eq!(on_show, Ok(Some(1)));
    assert_eq!(after_hide, vec![1]);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_pause_and_resume_parks_and_reschedules() {
    let source = MockPositionSource::new(0, true);
    let alive = Arc::new(AtomicBool::new(true));
    let (sink, emitted, mut rx) = make_recording_sink(&alive);
    let coordinator = LyricsSyncCoordinator::build(source.clone(), sink, None);
    coordinator.set_lyrics(LyricsTimeline::new(vec![30, 120], true), 0);
    coordinator.set_visible(true);

    let initial = timeout(Duration::from_millis(500), rx.recv()).await;
    let line0 = timeout(Duration::from_millis(500), rx.recv()).await;
    source.set_playing(false);
    coordinator.on_player_event(&PlayerEvent::Pause(true));
    sleep(Duration::from_millis(140)).await;
    let during_pause = rx.try_recv();
    source.set_position_ms(70);
    source.set_playing(true);
    coordinator.on_player_event(&PlayerEvent::Play(true));
    let resumed_line1 = timeout(Duration::from_millis(500), rx.recv()).await;
    let recorded = emitted.lock().unwrap().clone();

    assert_eq!(initial, Ok(Some(-1)));
    assert_eq!(line0, Ok(Some(0)));
    assert!(during_pause.is_err());
    assert_eq!(resumed_line1, Ok(Some(1)));
    assert_eq!(recorded, vec![-1, 0, 1]);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_seek_forward_backward_and_while_paused() {
    let source = MockPositionSource::new(0, true);
    let alive = Arc::new(AtomicBool::new(true));
    let (sink, emitted, mut rx) = make_recording_sink(&alive);
    let coordinator = LyricsSyncCoordinator::build(source.clone(), sink, None);
    coordinator.set_lyrics(LyricsTimeline::new(vec![500, 1_000, 1_060], true), 0);
    coordinator.set_visible(true);

    let initial = timeout(Duration::from_millis(500), rx.recv()).await;
    source.set_position_ms(1_010);
    coordinator.on_seeked(Duration::from_millis(1_010));
    let seek_line = timeout(Duration::from_millis(500), rx.recv()).await;
    let next_line = timeout(Duration::from_millis(500), rx.recv()).await;
    source.set_playing(false);
    coordinator.on_player_event(&PlayerEvent::Pause(true));
    source.set_position_ms(100);
    coordinator.on_seeked(Duration::from_millis(100));
    let paused_seek_line = timeout(Duration::from_millis(500), rx.recv()).await;
    sleep(Duration::from_millis(60)).await;
    let after_paused_wait = rx.try_recv();
    let recorded = emitted.lock().unwrap().clone();

    assert_eq!(initial, Ok(Some(-1)));
    assert_eq!(seek_line, Ok(Some(1)));
    assert_eq!(next_line, Ok(Some(2)));
    assert_eq!(paused_seek_line, Ok(Some(-1)));
    assert!(after_paused_wait.is_err());
    assert_eq!(recorded, vec![-1, 1, 2, -1]);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_time_update_ignores_normal_ticks_and_resyncs_on_drift() {
    let source = MockPositionSource::new(0, true);
    let alive = Arc::new(AtomicBool::new(true));
    let (sink, emitted, mut rx) = make_recording_sink(&alive);
    let coordinator = LyricsSyncCoordinator::build(source.clone(), sink, None);
    coordinator.set_lyrics(LyricsTimeline::new(vec![1_000, 3_000, 3_060], true), 0);
    coordinator.set_visible(true);

    let initial = timeout(Duration::from_millis(500), rx.recv()).await;
    coordinator.on_player_event(&PlayerEvent::TimeUpdate(ProtoDuration {
        seconds: 0,
        nanos: 100_000_000,
    }));
    sleep(Duration::from_millis(40)).await;
    let after_normal_tick = rx.try_recv();
    source.set_position_ms(3_010);
    coordinator.on_player_event(&PlayerEvent::TimeUpdate(ProtoDuration {
        seconds: 3,
        nanos: 10_000_000,
    }));
    let drift_line = timeout(Duration::from_millis(500), rx.recv()).await;
    let next_line = timeout(Duration::from_millis(500), rx.recv()).await;
    let recorded = emitted.lock().unwrap().clone();

    assert_eq!(initial, Ok(Some(-1)));
    assert!(after_normal_tick.is_err());
    assert_eq!(drift_line, Ok(Some(1)));
    assert_eq!(next_line, Ok(Some(2)));
    assert_eq!(recorded, vec![-1, 1, 2]);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_set_offset_shifts_active_line_and_reschedules() {
    let source = MockPositionSource::new(1_500, true);
    let alive = Arc::new(AtomicBool::new(true));
    let (sink, emitted, mut rx) = make_recording_sink(&alive);
    let coordinator = LyricsSyncCoordinator::build(source.clone(), sink, None);
    coordinator.set_lyrics(LyricsTimeline::new(vec![1_000, 3_000, 3_180], true), 0);
    coordinator.set_visible(true);

    let initial = timeout(Duration::from_millis(500), rx.recv()).await;
    let shifted_index = coordinator.set_offset(1_600);
    let next_line = timeout(Duration::from_millis(500), rx.recv()).await;
    let recorded = emitted.lock().unwrap().clone();

    assert_eq!(initial, Ok(Some(0)));
    assert_eq!(shifted_index, 1);
    assert_eq!(next_line, Ok(Some(2)));
    assert_eq!(recorded, vec![0, 2]);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_stalled_playback_applies_backoff_without_spinning() {
    let source = MockPositionSource::new(980, true);
    source.set_frozen(true);
    let alive = Arc::new(AtomicBool::new(true));
    let (sink, emitted, mut rx) = make_recording_sink(&alive);
    let coordinator = LyricsSyncCoordinator::build(source.clone(), sink, None);
    coordinator.set_lyrics(LyricsTimeline::new(vec![1_000, 1_400], true), 0);
    coordinator.set_visible(true);

    let initial = timeout(Duration::from_millis(500), rx.recv()).await;
    sleep(Duration::from_millis(60)).await;
    let while_stalled = rx.try_recv();
    source.set_frozen(false);
    source.set_position_ms(1_010);
    let line0 = timeout(Duration::from_millis(500), rx.recv()).await;
    let line1 = timeout(Duration::from_millis(500), rx.recv()).await;
    let recorded = emitted.lock().unwrap().clone();

    assert_eq!(initial, Ok(Some(-1)));
    assert!(while_stalled.is_err());
    assert_eq!(line0, Ok(Some(0)));
    assert_eq!(line1, Ok(Some(1)));
    assert_eq!(recorded, vec![-1, 0, 1]);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_plain_and_cleared_lyrics_park_without_emitting() {
    let source = MockPositionSource::new(0, true);
    let alive = Arc::new(AtomicBool::new(true));
    let (sink, emitted, mut rx) = make_recording_sink(&alive);
    let coordinator = LyricsSyncCoordinator::build(source.clone(), sink, None);
    coordinator.set_visible(true);

    let initial = timeout(Duration::from_millis(500), rx.recv()).await;
    let plain_index = coordinator.set_lyrics(LyricsTimeline::new(vec![20, 40], false), 0);
    sleep(Duration::from_millis(70)).await;
    let after_plain = rx.try_recv();
    coordinator.set_lyrics(LyricsTimeline::new(vec![30, 60], true), 0);
    coordinator.clear_lyrics();
    coordinator.on_player_event(&PlayerEvent::Loading(LoadingEvent {}));
    sleep(Duration::from_millis(80)).await;
    let after_clear = rx.try_recv();
    let recorded = emitted.lock().unwrap().clone();

    assert_eq!(initial, Ok(Some(-1)));
    assert_eq!(plain_index, -1);
    assert!(after_plain.is_err());
    assert!(after_clear.is_err());
    assert_eq!(recorded, vec![-1]);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_dropped_window_sink_stops_sync() {
    let source = MockPositionSource::new(0, true);
    let alive = Arc::new(AtomicBool::new(false));
    let (sink, emitted, _rx) = make_recording_sink(&alive);
    let coordinator = LyricsSyncCoordinator::build(source.clone(), sink, None);
    coordinator.set_lyrics(LyricsTimeline::new(vec![20, 40], true), 0);

    coordinator.set_visible(true);
    sleep(Duration::from_millis(60)).await;

    assert!(emitted.lock().unwrap().is_empty());
}

#[cfg(not(target_os = "android"))]
#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_dynamic_player_subscriptions_detach_when_hidden(
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext {
        sm: state_manager, ..
    } = state_manager_fixture;
    let player_handler = state_manager.get_player_handler();
    let source = MockPositionSource::new(0, false);
    let alive = Arc::new(AtomicBool::new(true));
    let (sink, emitted, _rx) = make_recording_sink(&alive);
    let coordinator =
        LyricsSyncCoordinator::build(source.clone(), sink, Some(state_manager.clone()));
    coordinator.set_lyrics(LyricsTimeline::new(vec![1_000, 3_000, 5_000], true), 0);

    coordinator.set_visible(true);
    player_handler
        .player_data
        .on_seeked
        .emit(Duration::from_millis(3_500));
    player_handler
        .player_data
        .emit_player_event(PlayerEvent::TimeUpdate(ProtoDuration {
            seconds: 5,
            nanos: 500_000_000,
        }));
    let while_visible = emitted.lock().unwrap().clone();
    coordinator.set_visible(false);
    player_handler
        .player_data
        .on_seeked
        .emit(Duration::from_millis(1_500));
    player_handler
        .player_data
        .emit_player_event(PlayerEvent::TimeUpdate(ProtoDuration {
            seconds: 0,
            nanos: 0,
        }));
    let after_hidden = emitted.lock().unwrap().clone();

    assert_eq!(while_visible, vec![-1, 1, 2]);
    assert_eq!(after_hidden, vec![-1, 1, 2]);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_loading_prevents_stale_position_until_play() {
    let source = MockPositionSource::new(120_000, true);
    let alive = Arc::new(AtomicBool::new(true));
    let (sink, emitted, mut rx) = make_recording_sink(&alive);
    let coordinator = LyricsSyncCoordinator::build(source.clone(), sink, None);
    coordinator.set_visible(true);
    let _ = timeout(Duration::from_millis(500), rx.recv()).await;

    coordinator.on_player_event(&PlayerEvent::Loading(LoadingEvent {}));
    let initial_during_loading =
        coordinator.set_lyrics(LyricsTimeline::new(vec![40, 120, 100_000], true), 0);
    sleep(Duration::from_millis(60)).await;
    let while_loading = rx.try_recv();
    source.set_position_ms(0);
    coordinator.on_player_event(&PlayerEvent::Play(true));
    let line0 = timeout(Duration::from_millis(500), rx.recv()).await;
    let line1 = timeout(Duration::from_millis(500), rx.recv()).await;
    let recorded = emitted.lock().unwrap().clone();

    assert_eq!(initial_during_loading, -1);
    assert!(while_loading.is_err());
    assert_eq!(line0, Ok(Some(0)));
    assert_eq!(line1, Ok(Some(1)));
    assert_eq!(recorded, vec![-1, 0, 1]);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_stopped_player_on_deadline_parks_cleanly() {
    let source = MockPositionSource::new(0, true);
    let alive = Arc::new(AtomicBool::new(true));
    let (sink, emitted, mut rx) = make_recording_sink(&alive);
    let coordinator = LyricsSyncCoordinator::build(source.clone(), sink, None);
    coordinator.set_lyrics(LyricsTimeline::new(vec![40, 120], true), 0);
    coordinator.set_visible(true);

    let initial = timeout(Duration::from_millis(500), rx.recv()).await;
    source.set_playing(false);
    sleep(Duration::from_millis(100)).await;
    let after_silent_stop = rx.try_recv();
    let recorded = emitted.lock().unwrap().clone();

    assert_eq!(initial, Ok(Some(-1)));
    assert!(after_silent_stop.is_err());
    assert_eq!(recorded, vec![-1]);
}

#[cfg(not(target_os = "android"))]
#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_slint_sink_does_not_disable_sync_when_called_off_ui_thread(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext {
        sm: state_manager, ..
    } = state_manager_fixture;
    let coordinator = LyricsSyncCoordinator::new(state_manager.clone(), main_window.as_weak());
    coordinator.set_lyrics(LyricsTimeline::new(vec![1_000, 3_000, 5_000], true), 0);
    coordinator.set_visible(true);
    let state_manager_bg = state_manager.clone();

    thread::spawn(move || {
        state_manager_bg
            .get_player_handler()
            .player_data
            .on_seeked
            .emit(Duration::from_millis(3_500));
    })
    .join()
    .expect("worker thread panicked");

    assert!(coordinator.is_visible());
}
