use std::{
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use assertables::assert_ok;
use extensions_proto::moosync::types::{
    LoadingEvent, PlayerEvent, PlayerState, player_event::Event,
};
use mpris::{MediaControlEvent, MediaPosition, SeekDirection};
use player::PlayerHandler;
use player_proto::moosync::types::RepeatMode;
use rstest::{fixture, rstest};
use songs_proto::moosync::types::{Album, Artist, InnerSong, PlaybackUrl, Song};
use tempdir::TempDir;
use tokio::{
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    time::timeout,
};
use tracing_test::traced_test;
use types::{
    player::{AudioPlayerContext, PlayerError, ValidSrc},
    plugin::PluginContext,
    prelude::core_to_proto_duration,
};

use crate::{
    StateManager,
    hooks::{
        Hook,
        mpris::{DEFAULT_SEEK_STEP, MprisHook},
    },
};

struct TestStateManagerContext {
    pub _temp_dir: TempDir,
    pub state_manager: StateManager,
}

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
fn state_manager_context() -> TestStateManagerContext {
    let temp_dir = TempDir::new("moosync_sm_mpris_hook_test").expect("failed to create temp dir");
    let test_dir = temp_dir.path().to_path_buf();
    let context = PluginContext {
        data_dir: test_dir.clone(),
        cache_dir: test_dir.clone(),
        tmp_dir: test_dir,
        #[cfg(target_os = "android")]
        android_context: types::android::AndroidJNIContext::default(),
    };
    let state_manager =
        StateManager::new_with_context(context).expect("failed to create state manager");
    TestStateManagerContext {
        _temp_dir: temp_dir,
        state_manager,
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mpris_hook_on_startup(state_manager_context: TestStateManagerContext) {
    let TestStateManagerContext { state_manager, .. } = state_manager_context;
    let hook = MprisHook::new();

    let startup_result = hook.on_startup(&state_manager).await;

    assert_ok!(startup_result);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mpris_hook_song_changed(state_manager_context: TestStateManagerContext) {
    let TestStateManagerContext { state_manager, .. } = state_manager_context;
    let hook = MprisHook::new();
    hook.on_startup(&state_manager)
        .await
        .expect("on_startup failed");
    let player_handler = state_manager.plugins.get::<PlayerHandler>();
    let song = Song {
        song: Some(InnerSong {
            title: Some("MPRIS Test Title".into()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("MPRIS Test Artist".into()),
            ..Default::default()
        }],
        album: Some(Album {
            album_name: Some("MPRIS Test Album".into()),
            ..Default::default()
        }),
        ..Default::default()
    };

    player_handler.player_data.on_song_changed.emit(Some(song));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mpris_hook_player_events(state_manager_context: TestStateManagerContext) {
    let TestStateManagerContext { state_manager, .. } = state_manager_context;
    let hook = MprisHook::new();
    hook.on_startup(&state_manager)
        .await
        .expect("on_startup failed");
    let player_handler = state_manager.plugins.get::<PlayerHandler>();

    player_handler
        .player_data
        .on_player_event
        .emit(PlayerEvent {
            event: Some(Event::Loading(LoadingEvent {})),
        });
    player_handler
        .player_data
        .on_player_event
        .emit(PlayerEvent {
            event: Some(Event::Play(true)),
        });
    player_handler
        .player_data
        .on_player_event
        .emit(PlayerEvent {
            event: Some(Event::Pause(true)),
        });
    player_handler
        .player_data
        .on_player_event
        .emit(PlayerEvent {
            event: Some(Event::TimeUpdate(Default::default())),
        });
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mpris_hook_startup_registers_persisted_song(
    state_manager_context: TestStateManagerContext,
) {
    let TestStateManagerContext { state_manager, .. } = state_manager_context;
    let player_handler = state_manager.plugins.get::<PlayerHandler>();
    let song = Song {
        song: Some(InnerSong {
            id: Some("persisted_1".into()),
            title: Some("Persisted Title".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    player_handler.add_to_queue(vec![song]).await;

    let hook = MprisHook::new();
    let startup_result = hook.on_startup(&state_manager).await;
    assert_ok!(startup_result);
}

struct SeekableTestPlayer {
    position: Mutex<Duration>,
    state: RwLock<PlayerState>,
    fail_get_pos: AtomicBool,
}

impl SeekableTestPlayer {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new() -> Self {
        Self {
            position: Mutex::new(Duration::ZERO),
            state: RwLock::new(PlayerState::Stopped),
            fail_get_pos: AtomicBool::new(false),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn current_position(&self) -> Duration { *self.position.lock().unwrap() }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_fail_get_pos(&self, fail: bool) { self.fail_get_pos.store(fail, Ordering::SeqCst); }
}

#[async_trait::async_trait]
impl AudioPlayerContext for SeekableTestPlayer {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_id(&self) -> &str { "test:mpris_seekable" }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn play(&self) -> Result<(), PlayerError> {
        *self.state.write().unwrap() = PlayerState::Playing;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn pause(&self) -> Result<(), PlayerError> {
        *self.state.write().unwrap() = PlayerState::Paused;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn stop(&self) -> Result<(), PlayerError> {
        *self.state.write().unwrap() = PlayerState::Stopped;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_volume(&self, _volume: u8) -> Result<(), PlayerError> { Ok(()) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_volume(&self) -> Result<u8, PlayerError> { Ok(100) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn seek(&self, pos: Duration) -> Result<(), PlayerError> {
        *self.position.lock().unwrap() = pos;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_current_pos(&self) -> Result<Duration, PlayerError> {
        if self.fail_get_pos.load(Ordering::SeqCst) {
            return Err(PlayerError::NoActivePlayer);
        }
        Ok(*self.position.lock().unwrap())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_player_state(&self) -> Result<PlayerState, PlayerError> {
        Ok(*self.state.read().unwrap())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn can_play(&self, src: &ValidSrc<'_>) -> bool {
        src.inner().starts_with("mpris_test://")
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_src<'a>(
        &self,
        _src: ValidSrc<'a>,
        _events_tx: UnboundedSender<Event>,
    ) -> Result<(), PlayerError> {
        *self.state.write().unwrap() = PlayerState::Playing;
        Ok(())
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn setup_seekable_player(
    state_manager: &StateManager,
    song_duration: Duration,
    initial_pos: Duration,
) -> (
    Arc<PlayerHandler>,
    Arc<SeekableTestPlayer>,
    UnboundedReceiver<Duration>,
) {
    let player_handler = state_manager.plugins.get::<PlayerHandler>();
    let player = Arc::new(SeekableTestPlayer::new());
    player_handler.add_context(player.clone());
    let song = Song {
        song: Some(InnerSong {
            id: Some("seekable_song".into()),
            title: Some("Seekable Song".into()),
            playback_url: Some(PlaybackUrl {
                url: "mpris_test://track/1".into(),
                ..Default::default()
            }),
            duration: Some(core_to_proto_duration(song_duration)),
            ..Default::default()
        }),
        ..Default::default()
    };
    player_handler.play_now(vec![song]).await;
    player_handler.seek(initial_pos).await;

    let (tx, rx) = unbounded_channel();
    player_handler.player_data.on_seeked.listen(move |pos| {
        let _ = tx.send(pos);
    });
    (player_handler, player, rx)
}

#[rstest]
#[case(45, Some(180), 45)]
#[case(250, Some(180), 180)]
#[case(250, None, 250)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_clamp_seek_target(
    #[case] target_secs: u64,
    #[case] max_duration_secs: Option<u64>,
    #[case] expected_secs: u64,
) {
    let target = Duration::from_secs(target_secs);
    let max_duration = max_duration_secs.map(Duration::from_secs);

    let clamped = MprisHook::clamp_seek_target(target, max_duration);

    assert_eq!(clamped, Duration::from_secs(expected_secs));
}

#[rstest]
#[case(45, SeekDirection::Forward, 15, Some(180), 60)]
#[case(170, SeekDirection::Forward, 20, Some(180), 180)]
#[case(170, SeekDirection::Forward, 20, None, 190)]
#[case(45, SeekDirection::Backward, 15, Some(180), 30)]
#[case(10, SeekDirection::Backward, 25, Some(180), 0)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_compute_relative_seek_target(
    #[case] current_secs: u64,
    #[case] direction: SeekDirection,
    #[case] delta_secs: u64,
    #[case] max_duration_secs: Option<u64>,
    #[case] expected_secs: u64,
) {
    let current = Duration::from_secs(current_secs);
    let delta = Duration::from_secs(delta_secs);
    let max_duration = max_duration_secs.map(Duration::from_secs);

    let target = MprisHook::compute_relative_seek_target(current, direction, delta, max_duration);

    assert_eq!(target, Duration::from_secs(expected_secs));
}

#[rstest]
#[case(None, None)]
#[case(Some(0), None)]
#[case(Some(u64::MAX), None)]
#[case(Some(180), Some(180))]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_current_song_duration(
    state_manager_context: TestStateManagerContext,
    #[case] duration_secs: Option<u64>,
    #[case] expected_secs: Option<u64>,
) {
    let TestStateManagerContext { state_manager, .. } = state_manager_context;
    let player_handler = state_manager.plugins.get::<PlayerHandler>();
    if let Some(secs) = duration_secs {
        let song = Song {
            song: Some(InnerSong {
                id: Some("duration_song".into()),
                duration: Some(core_to_proto_duration(Duration::from_secs(secs))),
                ..Default::default()
            }),
            ..Default::default()
        };
        player_handler.add_to_queue(vec![song]).await;
    }

    let resolved = MprisHook::current_song_duration(&player_handler);

    assert_eq!(resolved, expected_secs.map(Duration::from_secs));
}

#[rstest]
#[case(45, 45)]
#[case(250, 180)]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mpris_hook_set_position(
    state_manager_context: TestStateManagerContext,
    #[case] requested_secs: u64,
    #[case] expected_secs: u64,
) {
    let TestStateManagerContext { state_manager, .. } = state_manager_context;
    let (player_handler, player, mut rx) =
        setup_seekable_player(&state_manager, Duration::from_secs(180), Duration::ZERO).await;

    MprisHook::handle_media_control_event(
        &player_handler,
        MediaControlEvent::SetPosition(MediaPosition(Duration::from_secs(requested_secs))),
    );

    let seeked = timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("timed out waiting for seek")
        .expect("on_seeked channel closed");
    assert_eq!(seeked, Duration::from_secs(expected_secs));
    assert_eq!(
        player.current_position(),
        Duration::from_secs(expected_secs)
    );
}

#[rstest]
#[case(SeekDirection::Forward, 15, 60)]
#[case(SeekDirection::Backward, 100, 0)]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mpris_hook_seek_by(
    state_manager_context: TestStateManagerContext,
    #[case] direction: SeekDirection,
    #[case] delta_secs: u64,
    #[case] expected_secs: u64,
) {
    let TestStateManagerContext { state_manager, .. } = state_manager_context;
    let (player_handler, player, mut rx) = setup_seekable_player(
        &state_manager,
        Duration::from_secs(180),
        Duration::from_secs(45),
    )
    .await;

    MprisHook::handle_media_control_event(
        &player_handler,
        MediaControlEvent::SeekBy(direction, Duration::from_secs(delta_secs)),
    );

    let seeked = timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("timed out waiting for seek")
        .expect("on_seeked channel closed");
    assert_eq!(seeked, Duration::from_secs(expected_secs));
    assert_eq!(
        player.current_position(),
        Duration::from_secs(expected_secs)
    );
}

#[rstest]
#[case(SeekDirection::Forward, 45 + DEFAULT_SEEK_STEP.as_secs())]
#[case(SeekDirection::Backward, 45 - DEFAULT_SEEK_STEP.as_secs())]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mpris_hook_seek(
    state_manager_context: TestStateManagerContext,
    #[case] direction: SeekDirection,
    #[case] expected_secs: u64,
) {
    let TestStateManagerContext { state_manager, .. } = state_manager_context;
    let (player_handler, player, mut rx) = setup_seekable_player(
        &state_manager,
        Duration::from_secs(180),
        Duration::from_secs(45),
    )
    .await;

    MprisHook::handle_media_control_event(&player_handler, MediaControlEvent::Seek(direction));

    let seeked = timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("timed out waiting for seek")
        .expect("on_seeked channel closed");
    assert_eq!(seeked, Duration::from_secs(expected_secs));
    assert_eq!(
        player.current_position(),
        Duration::from_secs(expected_secs)
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mpris_hook_relative_seek_get_pos_error(
    state_manager_context: TestStateManagerContext,
) {
    let TestStateManagerContext { state_manager, .. } = state_manager_context;
    let (player_handler, player, mut rx) = setup_seekable_player(
        &state_manager,
        Duration::from_secs(180),
        Duration::from_secs(45),
    )
    .await;
    player.set_fail_get_pos(true);

    MprisHook::handle_media_control_event(
        &player_handler,
        MediaControlEvent::SeekBy(SeekDirection::Forward, Duration::from_secs(10)),
    );

    let recv_result = timeout(Duration::from_millis(50), rx.recv()).await;
    assert!(recv_result.is_err());
    assert_eq!(player.current_position(), Duration::from_secs(45));
    assert!(logs_contain(
        "Failed to get current position for MPRIS seek"
    ));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mpris_hook_syncs_metadata_on_pause_with_current_song(
    state_manager_context: TestStateManagerContext,
) {
    let TestStateManagerContext { state_manager, .. } = state_manager_context;
    let hook = MprisHook::new();
    hook.on_startup(&state_manager)
        .await
        .expect("on_startup failed");
    let player_handler = state_manager.plugins.get::<PlayerHandler>();
    let song = Song {
        song: Some(InnerSong {
            id: Some("sync_meta_1".into()),
            title: Some("Sync Title".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    player_handler.player_data.clear_and_set(vec![song]);

    player_handler
        .player_data
        .on_player_event
        .emit(PlayerEvent {
            event: Some(Event::Pause(true)),
        });

    assert!(!logs_contain(
        "Failed to sync MPRIS metadata on playback event"
    ));
    assert!(!logs_contain("Failed to update MPRIS playback state"));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mpris_hook_toggle_repeat_and_shuffle(state_manager_context: TestStateManagerContext) {
    let TestStateManagerContext { state_manager, .. } = state_manager_context;
    let player_handler = state_manager.plugins.get::<PlayerHandler>();
    player_handler
        .player_data
        .set_repeat_mode(RepeatMode::RepeatNone);

    MprisHook::handle_media_control_event(&player_handler, MediaControlEvent::ToggleRepeat);
    assert_eq!(
        player_handler.player_data.get_repeat_mode(),
        RepeatMode::RepeatOnce
    );

    MprisHook::handle_media_control_event(&player_handler, MediaControlEvent::ToggleRepeat);
    assert_eq!(
        player_handler.player_data.get_repeat_mode(),
        RepeatMode::RepeatInfinite
    );

    MprisHook::handle_media_control_event(&player_handler, MediaControlEvent::ToggleRepeat);
    assert_eq!(
        player_handler.player_data.get_repeat_mode(),
        RepeatMode::RepeatNone
    );

    MprisHook::handle_media_control_event(&player_handler, MediaControlEvent::Shuffle);
}
