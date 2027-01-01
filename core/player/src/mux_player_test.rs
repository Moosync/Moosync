use std::{
    error::Error,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use assertables::{assert_err, assert_ok};
use async_trait::async_trait;
use cache::CacheManager;
use extensions_proto::moosync::types::{
    PlaybackDetailsRequestedResponse, PlayerState, player_event::Event,
};
use rstest::{fixture, rstest};
use songs_proto::moosync::types::{InnerSong, PlaybackUrl, Song};
use tempdir::TempDir;
use tokio::sync::mpsc::UnboundedSender;
use tracing_test::traced_test;
use types::{
    player::{AudioCacheContext, AudioCacheStatus},
    subscription::SubscriberList,
};

use crate::{
    cache::{DiskAudioCacheContext, sparse_file::SparseCacheFile},
    context::{AudioPlayerContext, DummyAudioPlayerContext},
    error::PlayerError,
    mux_player::MuxPlayer,
    rodio::{get_cpal_default_sample_rate, get_system_sample_rate},
    source::{FallbackResolution, SourceResolver, ValidSrc},
};

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
fn mux_player() -> MuxPlayer {
    MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![Arc::new(DummyAudioPlayerContext::new())],
    )
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_initial_state(mux_player: MuxPlayer) {
    let state = mux_player.get_player_state().await;

    assert_eq!(state, PlayerState::Stopped);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_can_play_unsupported_url(mux_player: MuxPlayer) {
    let can_play_ftp = mux_player
        .can_play(ValidSrc::new_url("ftp://example.com"))
        .await;

    assert!(!can_play_ftp);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_load_unsupported_url(mux_player: MuxPlayer) {
    let song = Song {
        song: Some(InnerSong {
            playback_url: Some(songs_proto::moosync::types::PlaybackUrl {
                url: "ftp://example.com/audio.mp3".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };

    let result = mux_player.load(&song).await;

    assert_err!(result.as_ref());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_pause(mux_player: MuxPlayer) {
    let result = mux_player.pause().await;

    assert_ok!(result);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_stop(mux_player: MuxPlayer) {
    let result = mux_player.stop().await;

    assert_ok!(result);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_set_volume(mux_player: MuxPlayer) {
    let result = mux_player.set_volume(90).await;

    assert_ok!(result);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_seek(mux_player: MuxPlayer) {
    let result = mux_player.seek(Duration::from_secs(5)).await;

    assert_ok!(result);
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_get_system_sample_rate() {
    let rate = get_system_sample_rate();
    assert!(rate >= 8000, "Expected valid sample rate, got {}", rate);

    let cpal_rate = get_cpal_default_sample_rate();
    assert!(
        cpal_rate >= 8000,
        "Expected valid cpal rate, got {}",
        cpal_rate
    );
}

#[derive(Default)]
struct RejectAudioPlayer;

#[async_trait]
impl crate::context::AudioPlayerContext for RejectAudioPlayer {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_id(&self) -> &str { "reject" }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn can_play(&self, _src: &ValidSrc<'_>) -> bool { false }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_src<'a>(
        &self,
        _src: ValidSrc<'a>,
        _events_tx: tokio::sync::mpsc::UnboundedSender<
            extensions_proto::moosync::types::player_event::Event,
        >,
    ) -> Result<(), crate::error::PlayerError> {
        Err(crate::error::PlayerError::NoPlayerFound(Box::default()))
    }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn play(&self) -> Result<(), crate::error::PlayerError> { Ok(()) }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn pause(&self) -> Result<(), crate::error::PlayerError> { Ok(()) }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn stop(&self) -> Result<(), crate::error::PlayerError> { Ok(()) }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_volume(&self, _vol: u8) -> Result<(), crate::error::PlayerError> { Ok(()) }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn seek(&self, _pos: Duration) -> Result<(), crate::error::PlayerError> { Ok(()) }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_volume(&self) -> Result<u8, crate::error::PlayerError> { Ok(100) }
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_current_pos(&self) -> Result<Duration, crate::error::PlayerError> {
        Ok(Duration::from_secs(0))
    }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_player_state(&self) -> Result<PlayerState, crate::error::PlayerError> {
        Ok(PlayerState::Stopped)
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_no_player_found() {
    let mux =
        MuxPlayer::new_with_contexts(SubscriberList::new(), vec![Arc::new(RejectAudioPlayer)]);

    let song = Song {
        song: Some(InnerSong {
            playback_url: Some(songs_proto::moosync::types::PlaybackUrl {
                url: "https://example.com/audio.mp3".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };

    let result = mux.load(&song).await;

    assert_err!(result.as_ref());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_play_success(mux_player: MuxPlayer) {
    let song = Song {
        song: Some(InnerSong {
            playback_url: Some(songs_proto::moosync::types::PlaybackUrl {
                url: "https://example.com/audio.mp3".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };

    assert_ok!(mux_player.load(&song).await);
    let play_res = mux_player.play().await;
    assert_ok!(play_res);
    assert_eq!(mux_player.get_player_state().await, PlayerState::Playing);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_load_song_resolution() {
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![Arc::new(DummyAudioPlayerContext::new())],
    );

    struct MockMuxResolver;

    #[async_trait]
    impl SourceResolver for MockMuxResolver {
        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn Error + Send + Sync>> {
            Ok(PlaybackDetailsRequestedResponse {
                url: "https://resolved.example.com/stream.mp3".to_string(),
                duration: None,
                decryption_key: None,
                ..Default::default()
            })
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve_fallback(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn Error + Send + Sync>> {
            Ok(PlaybackDetailsRequestedResponse {
                url: "https://resolved.example.com/stream.mp3".to_string(),
                duration: None,
                decryption_key: None,
                ..Default::default()
            })
        }
    }

    mux.set_resolver(Arc::new(MockMuxResolver));

    let stream_song = Song {
        song: Some(InnerSong {
            id: Some("ext:456".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let res = mux.load_song(&stream_song).await;
    assert_ok!(res);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_fallback_switching() {
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![
            Arc::new(RejectAudioPlayer),
            Arc::new(DummyAudioPlayerContext::new()),
        ],
    );

    let valid_src = ValidSrc::new_url("https://example.com/stream.mp3");
    let load_res = mux.load_src(valid_src).await;

    assert_ok!(load_res);
}

struct FailingSetSrcPlayer;

#[async_trait]
impl crate::context::AudioPlayerContext for FailingSetSrcPlayer {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_id(&self) -> &str { "failing" }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn can_play(&self, _src: &ValidSrc<'_>) -> bool { true }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_src<'a>(
        &self,
        _src: ValidSrc<'a>,
        _events_tx: tokio::sync::mpsc::UnboundedSender<
            extensions_proto::moosync::types::player_event::Event,
        >,
    ) -> Result<(), crate::error::PlayerError> {
        Err(crate::error::PlayerError::NoPlayerFound(Box::default()))
    }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn play(&self) -> Result<(), crate::error::PlayerError> { Ok(()) }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn pause(&self) -> Result<(), crate::error::PlayerError> { Ok(()) }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn stop(&self) -> Result<(), crate::error::PlayerError> { Ok(()) }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_volume(&self, _vol: u8) -> Result<(), crate::error::PlayerError> { Ok(()) }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn seek(&self, _pos: Duration) -> Result<(), crate::error::PlayerError> { Ok(()) }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_volume(&self) -> Result<u8, crate::error::PlayerError> { Ok(100) }
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_current_pos(&self) -> Result<Duration, crate::error::PlayerError> {
        Ok(Duration::from_secs(0))
    }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_player_state(&self) -> Result<PlayerState, crate::error::PlayerError> {
        Ok(PlayerState::Stopped)
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_active_player_failure_fallback() {
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![
            Arc::new(FailingSetSrcPlayer),
            Arc::new(DummyAudioPlayerContext::new()),
        ],
    );

    let valid_src = ValidSrc::new_url("https://example.com/stream.mp3");
    let load_res = mux.load_src(valid_src).await;
    assert_ok!(load_res);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_all_players_failing() {
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![Arc::new(FailingSetSrcPlayer), Arc::new(RejectAudioPlayer)],
    );

    let valid_src = ValidSrc::new_url("https://example.com/stream.mp3");
    let load_res = mux.load_src(valid_src).await;
    assert_err!(load_res);

    let dummy_song = Song::default();
    let song_load_res = mux.load_song(&dummy_song).await;
    assert_err!(song_load_res);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_ended_event_propagation() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let ended_flag = Arc::new(AtomicBool::new(false));
    let ended_flag_clone = ended_flag.clone();
    let on_ended_list = SubscriberList::new();
    on_ended_list.listen(move |()| {
        ended_flag_clone.store(true, Ordering::SeqCst);
    });

    let player = Arc::new(TrackingPlayer::new("tracking", "https:"));
    let mux = MuxPlayer::new_with_contexts(on_ended_list, vec![player.clone()]);

    let valid_src = ValidSrc::new_url("https://example.com/stream.mp3");
    assert_ok!(mux.load_src(valid_src).await);

    player.emit(Event::Ended(String::new()));

    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(ended_flag.load(Ordering::SeqCst));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_dynamic_registration() {
    let mux =
        MuxPlayer::new_with_contexts(SubscriberList::new(), vec![Arc::new(RejectAudioPlayer)]);

    let valid_src = ValidSrc::new_url("https://example.com/stream.mp3");
    assert_err!(mux.load_src(valid_src.clone()).await);

    // Dynamically add dummy player
    mux.add_player(Arc::new(DummyAudioPlayerContext::new()));
    assert_ok!(mux.load_src(valid_src.clone()).await);

    // Dynamically remove dummy player
    mux.remove_player("dummy");
    assert_err!(mux.load_src(valid_src).await);
}

struct AdvancedMockResolver {
    ext_a_url: Option<String>,
    fallback_url: Option<String>,
}

#[async_trait]
impl SourceResolver for AdvancedMockResolver {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve(
        &self,
        song: &Song,
        _is_prefetch: bool,
    ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn Error + Send + Sync>> {
        let ext = song.song.as_ref().and_then(|s| s.extension.as_deref());
        if ext == Some("ext_a")
            && let Some(ref url) = self.ext_a_url
        {
            return Ok(PlaybackDetailsRequestedResponse {
                url: url.clone(),
                duration: None,
                decryption_key: None,
                ..Default::default()
            });
        }
        Err(Box::new(crate::error::PlayerError::NoSrcFound(Box::new(
            song.clone(),
        ))))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve_fallback(
        &self,
        _song: &Song,
        _is_prefetch: bool,
    ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn Error + Send + Sync>> {
        if let Some(ref url) = self.fallback_url {
            return Ok(PlaybackDetailsRequestedResponse {
                url: url.clone(),
                duration: None,
                decryption_key: None,
                ..Default::default()
            });
        }
        Err(Box::new(crate::error::PlayerError::NoSrcFound(Box::new(
            _song.clone(),
        ))))
    }
}

struct MockExtensionPlayer {
    id: String,
    prefix: String,
}

#[async_trait]
impl crate::context::AudioPlayerContext for MockExtensionPlayer {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_id(&self) -> &str { &self.id }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn can_play(&self, src: &ValidSrc<'_>) -> bool { src.inner().starts_with(&self.prefix) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_src<'a>(
        &self,
        _src: ValidSrc<'a>,
        _events_tx: tokio::sync::mpsc::UnboundedSender<
            extensions_proto::moosync::types::player_event::Event,
        >,
    ) -> Result<(), crate::error::PlayerError> {
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn play(&self) -> Result<(), crate::error::PlayerError> { Ok(()) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn pause(&self) -> Result<(), crate::error::PlayerError> { Ok(()) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn stop(&self) -> Result<(), crate::error::PlayerError> { Ok(()) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_volume(&self, _vol: u8) -> Result<(), crate::error::PlayerError> { Ok(()) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn seek(&self, _pos: Duration) -> Result<(), crate::error::PlayerError> { Ok(()) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_volume(&self) -> Result<u8, crate::error::PlayerError> { Ok(100) }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_current_pos(&self) -> Result<Duration, crate::error::PlayerError> { Ok(Duration::ZERO) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_player_state(&self) -> Result<PlayerState, crate::error::PlayerError> {
        Ok(PlayerState::Stopped)
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_url_resolution_rule_1_existing_playback_url() {
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![Arc::new(DummyAudioPlayerContext::new())],
    );
    let resolver = Arc::new(AdvancedMockResolver {
        ext_a_url: None,
        fallback_url: None,
    });
    mux.set_resolver(resolver);

    let song = Song {
        song: Some(InnerSong {
            playback_url: Some(songs_proto::moosync::types::PlaybackUrl {
                url: "https://example.com/rule1.mp3".to_string(),
                ..Default::default()
            }),
            extension: Some("ext_a".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let result = mux.load_song(&song).await;

    assert_ok!(result);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_url_resolution_rule_2_same_extension_resolves_url() {
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![Arc::new(DummyAudioPlayerContext::new())],
    );
    let resolver = Arc::new(AdvancedMockResolver {
        ext_a_url: Some("https://example.com/resolved_by_a.mp3".to_string()),
        fallback_url: None,
    });
    mux.set_resolver(resolver);

    let song = Song {
        song: Some(InnerSong {
            playback_url: None,
            extension: Some("ext_a".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let result = mux.load_song(&song).await;

    assert_ok!(result);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_url_resolution_rule_3_same_extension_player_provider() {
    let custom_player = Arc::new(MockExtensionPlayer {
        id: "extension:ext_player".to_string(),
        prefix: "custom_scheme://".to_string(),
    });
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![Arc::new(RejectAudioPlayer), custom_player],
    );
    let resolver = Arc::new(AdvancedMockResolver {
        ext_a_url: None,
        fallback_url: None,
    });
    mux.set_resolver(resolver);

    let song = Song {
        song: Some(InnerSong {
            playback_url: None,
            url: Some("custom_scheme://track/789".to_string()),
            extension: Some("ext_player".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let result = mux.load_song(&song).await;

    assert_ok!(result);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_url_resolution_rule_4_fallback_url_resolution() {
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![Arc::new(DummyAudioPlayerContext::new())],
    );
    let resolver = Arc::new(AdvancedMockResolver {
        ext_a_url: None,
        fallback_url: Some("https://example.com/fallback_resolved.mp3".to_string()),
    });
    mux.set_resolver(resolver);

    let song = Song {
        song: Some(InnerSong {
            playback_url: None,
            extension: Some("ext_unsupported".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let result = mux.load_song(&song).await;

    assert_ok!(result);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_url_resolution_rule_4_fallback_player_provider() {
    let fallback_player = Arc::new(MockExtensionPlayer {
        id: "extension:ext_other".to_string(),
        prefix: "fallback_player://".to_string(),
    });
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![Arc::new(RejectAudioPlayer), fallback_player],
    );
    let resolver = Arc::new(AdvancedMockResolver {
        ext_a_url: None,
        fallback_url: None,
    });
    mux.set_resolver(resolver);

    let song = Song {
        song: Some(InnerSong {
            playback_url: None,
            url: Some("fallback_player://track/999".to_string()),
            extension: Some("ext_unsupported".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let result = mux.load_song(&song).await;

    assert_ok!(result);
}

struct TrackingPlayer {
    id: &'static str,
    scheme: &'static str,
    stop_count: Arc<AtomicUsize>,
    events_tx: Mutex<Option<UnboundedSender<Event>>>,
    last_src: Mutex<Option<String>>,
    last_prefetch_src: Mutex<Option<String>>,
}

impl TrackingPlayer {
    fn new(id: &'static str, scheme: &'static str) -> Self {
        Self {
            id,
            scheme,
            stop_count: Arc::new(AtomicUsize::new(0)),
            events_tx: Mutex::new(None),
            last_src: Mutex::new(None),
            last_prefetch_src: Mutex::new(None),
        }
    }

    fn emit(&self, event: Event) {
        if let Some(tx) = self.events_tx.lock().unwrap().as_ref() {
            let _ = tx.send(event);
        }
    }
}

#[async_trait]
impl AudioPlayerContext for TrackingPlayer {
    fn get_id(&self) -> &str { self.id }
    async fn get_player_state(&self) -> Result<PlayerState, PlayerError> {
        Ok(PlayerState::Stopped)
    }
    async fn get_volume(&self) -> Result<u8, PlayerError> { Ok(100) }
    fn get_current_pos(&self) -> Result<Duration, PlayerError> { Ok(Duration::ZERO) }
    async fn can_play(&self, src: &ValidSrc<'_>) -> bool { src.inner().starts_with(self.scheme) }
    async fn set_src<'a>(
        &self,
        src: ValidSrc<'a>,
        events_tx: UnboundedSender<Event>,
    ) -> Result<(), PlayerError> {
        *self.last_src.lock().unwrap() = Some(src.inner().into_owned());
        *self.events_tx.lock().unwrap() = Some(events_tx);
        Ok(())
    }
    async fn prefetch_next<'a>(
        &self,
        src: ValidSrc<'a>,
        _events_tx: UnboundedSender<Event>,
    ) -> Result<bool, PlayerError> {
        *self.last_prefetch_src.lock().unwrap() = Some(src.inner().into_owned());
        Ok(true)
    }
    async fn play(&self) -> Result<(), PlayerError> { Ok(()) }
    async fn pause(&self) -> Result<(), PlayerError> { Ok(()) }
    async fn stop(&self) -> Result<(), PlayerError> {
        self.stop_count.fetch_add(1, Ordering::SeqCst);
        self.emit(Event::Ended(String::new()));
        Ok(())
    }
    async fn seek(&self, _pos: Duration) -> Result<(), PlayerError> { Ok(()) }
    async fn set_volume(&self, _volume: u8) -> Result<(), PlayerError> { Ok(()) }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_forwards_non_ended_events() {
    let player = Arc::new(TrackingPlayer::new("tracking", "https:"));
    let mux = MuxPlayer::new_with_contexts(SubscriberList::new(), vec![player.clone()]);
    let received = Arc::new(Mutex::new(Vec::new()));
    let received_clone = Arc::clone(&received);
    mux.on_player_event.listen(move |event| {
        if let Some(ev) = event.event {
            received_clone.lock().unwrap().push(ev);
        }
    });
    assert_ok!(
        mux.load_src(ValidSrc::new_url("https://example.com/stream.mp3"))
            .await
    );

    player.emit(Event::Pause(true));
    player.emit(Event::TimeUpdate(types::prelude::core_to_proto_duration(
        Duration::from_secs(12),
    )));
    tokio::time::sleep(Duration::from_millis(20)).await;

    let events = received.lock().unwrap();
    assert_eq!(events.len(), 2);
    assert!(matches!(events[0], Event::Pause(true)));
    assert!(matches!(events[1], Event::TimeUpdate(_)));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_stops_previous_player_and_ignores_stale_events() {
    let ended_flag = Arc::new(AtomicBool::new(false));
    let ended_flag_clone = ended_flag.clone();
    let on_ended_list = SubscriberList::new();
    on_ended_list.listen(move |()| {
        ended_flag_clone.store(true, Ordering::SeqCst);
    });

    let player_a = Arc::new(TrackingPlayer::new("player_a", "spotify:"));
    let player_b = Arc::new(TrackingPlayer::new("player_b", "file:"));

    let mux = MuxPlayer::new_with_contexts(on_ended_list, vec![player_a.clone(), player_b.clone()]);

    assert_ok!(mux.load_src(ValidSrc::new_url("spotify:track:123")).await);
    assert_ok!(mux.load_src(ValidSrc::new_url("file:///song.mp3")).await);
    tokio::time::sleep(Duration::from_millis(50)).await;

    assert_eq!(player_a.stop_count.load(Ordering::SeqCst), 1);
    assert!(!ended_flag.load(Ordering::SeqCst));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_cross_player_crossfade_and_config() {
    let player_a = Arc::new(TrackingPlayer::new("player_a", "spotify:"));
    let player_b = Arc::new(TrackingPlayer::new("player_b", "https://"));
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![player_a.clone(), player_b.clone()],
    );

    let cfg = types::player::PlaybackAudioConfig {
        gapless_enabled: true,
        crossfade_duration: Duration::from_secs(3),
        volume_normalization: true,
        target_lufs: -14.0,
    };
    mux.set_config(cfg);

    let song_a = Song {
        song: Some(songs_proto::moosync::types::InnerSong {
            id: Some("a".to_string()),
            playback_url: Some(songs_proto::moosync::types::PlaybackUrl {
                url: "spotify:track:1".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    let song_b = Song {
        song: Some(songs_proto::moosync::types::InnerSong {
            id: Some("b".to_string()),
            playback_url: Some(songs_proto::moosync::types::PlaybackUrl {
                url: "https://example.com/b.mp3".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };

    assert_ok!(mux.load_song(&song_a).await);
    let crossfaded = assert_ok!(mux.crossfade_to_song(&song_b, Duration::from_secs(3)).await);

    assert!(crossfaded);
    assert_eq!(mux.get_config(), cfg);
    assert_ok!(mux.stop().await);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_stops_all_other_and_fading_players() {
    let player_a = Arc::new(TrackingPlayer::new("player_a", "spotify:"));
    let player_b = Arc::new(TrackingPlayer::new("player_b", "https://"));
    let player_c = Arc::new(TrackingPlayer::new("player_c", "file://"));
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![player_a.clone(), player_b.clone(), player_c.clone()],
    );

    let song_a = Song {
        song: Some(songs_proto::moosync::types::InnerSong {
            id: Some("a".to_string()),
            playback_url: Some(songs_proto::moosync::types::PlaybackUrl {
                url: "spotify:track:1".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    let song_b = Song {
        song: Some(songs_proto::moosync::types::InnerSong {
            id: Some("b".to_string()),
            playback_url: Some(songs_proto::moosync::types::PlaybackUrl {
                url: "https://example.com/b.mp3".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };

    assert_ok!(mux.load_song(&song_a).await);
    assert_ok!(mux.crossfade_to_song(&song_b, Duration::from_secs(2)).await);
    assert_eq!(player_a.stop_count.load(Ordering::SeqCst), 0);

    assert_ok!(mux.load_song(&song_b).await);

    assert!(player_a.stop_count.load(Ordering::SeqCst) >= 1);
    assert!(player_c.stop_count.load(Ordering::SeqCst) >= 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_ignores_stale_ended_after_invalidate() {
    let player = Arc::new(TrackingPlayer::new("tracking", "https:"));
    let ended_count = Arc::new(AtomicUsize::new(0));
    let ended_count_clone = Arc::clone(&ended_count);
    let on_ended = SubscriberList::new();
    on_ended.listen(move |()| {
        ended_count_clone.fetch_add(1, Ordering::SeqCst);
    });
    let mux = MuxPlayer::new_with_contexts(on_ended, vec![player.clone()]);

    assert_ok!(
        mux.load_src(ValidSrc::new_url("https://example.com/a.mp3"))
            .await
    );
    mux.invalidate_pending_ended();
    player.emit(Event::Ended(String::new()));
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(ended_count.load(Ordering::SeqCst), 0);

    assert_ok!(
        mux.load_src(ValidSrc::new_url("https://example.com/b.mp3"))
            .await
    );
    player.emit(Event::Ended(String::new()));
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(ended_count.load(Ordering::SeqCst), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_playback_source_string() {
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![Arc::new(DummyAudioPlayerContext::new())],
    );
    mux.set_resolver(Arc::new(AdvancedMockResolver {
        ext_a_url: Some("https://example.com/a.mp3".to_string()),
        fallback_url: None,
    }));
    let song = Song {
        song: Some(InnerSong {
            id: Some("src_song".to_string()),
            extension: Some("ext_a".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    assert_ok!(mux.load_song(&song).await);
    let resolved = mux.get_playback_source();
    let _ = mux.stop().await;
    let cleared = mux.get_playback_source();

    assert_eq!(resolved, "Resolved by: ext_a • Player: dummy");
    assert_eq!(cleared, "");
}

fn write_complete_cache_entry(cache_dir: &Path, cache_key: &str) {
    let manager = Arc::new(CacheManager::new(cache_dir.to_path_buf()));
    let mut store = SparseCacheFile::open_or_create(manager, cache_key, None).unwrap();
    store.write_chunk(0, b"cached-audio").unwrap();
    store.meta.total_size = Some(12);
    assert!(store.meta.check_complete());
    store.persist_meta().unwrap();
}

fn expired_song(url: &str, cache_key: Option<&str>) -> Song {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let mut playback_url = PlaybackUrl {
        url: url.to_string(),
        expires_at: Some(Default::default()),
        decryption_key: None,
        cache_key: cache_key.map(str::to_string),
    };
    if let Some(ts) = playback_url.expires_at.as_mut() {
        ts.seconds = now_secs - 60;
    }
    Song {
        song: Some(InnerSong {
            id: Some("expired_cached_song".to_string()),
            extension: Some("ext_a".to_string()),
            playback_url: Some(playback_url),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_expired_cached_url_plays_when_resolve_fails() {
    let tmp = TempDir::new("mux_expired_cached_fail").unwrap();
    write_complete_cache_entry(tmp.path(), "stable-key-1");
    let player = Arc::new(TrackingPlayer::new("tracking", "https://"));
    let mux = MuxPlayer::new_with_contexts(SubscriberList::new(), vec![player.clone()]);
    mux.set_audio_cache_context(Arc::new(DiskAudioCacheContext::new(
        tmp.path().to_path_buf(),
    )));
    mux.set_resolver(Arc::new(AdvancedMockResolver {
        ext_a_url: None,
        fallback_url: None,
    }));
    let song = expired_song("https://example.com/expired.mp3", Some("stable-key-1"));

    let result = mux.load_song(&song).await;

    assert_ok!(result);
    assert_eq!(
        player.last_src.lock().unwrap().as_deref(),
        Some("https://example.com/expired.mp3")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_expired_cached_url_prefers_new_url_when_resolve_succeeds() {
    let tmp = TempDir::new("mux_expired_cached_ok").unwrap();
    write_complete_cache_entry(tmp.path(), "stable-key-2");
    let player = Arc::new(TrackingPlayer::new("tracking", "https://"));
    let mux = MuxPlayer::new_with_contexts(SubscriberList::new(), vec![player.clone()]);
    mux.set_audio_cache_context(Arc::new(DiskAudioCacheContext::new(
        tmp.path().to_path_buf(),
    )));
    mux.set_resolver(Arc::new(AdvancedMockResolver {
        ext_a_url: Some("https://example.com/fresh.mp3".to_string()),
        fallback_url: None,
    }));
    let song = expired_song("https://example.com/expired.mp3", Some("stable-key-2"));

    let result = mux.load_song_with_details(&song).await;

    let details = result.unwrap();
    assert_eq!(
        player.last_src.lock().unwrap().as_deref(),
        Some("https://example.com/fresh.mp3")
    );
    assert_eq!(
        details.playback_url.as_ref().map(|p| p.url.as_str()),
        Some("https://example.com/fresh.mp3")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_expired_uncached_url_does_not_play_when_resolve_fails() {
    let tmp = TempDir::new("mux_expired_uncached").unwrap();
    let player = Arc::new(TrackingPlayer::new("tracking", "https://"));
    let mux = MuxPlayer::new_with_contexts(SubscriberList::new(), vec![player.clone()]);
    mux.set_audio_cache_context(Arc::new(DiskAudioCacheContext::new(
        tmp.path().to_path_buf(),
    )));
    mux.set_resolver(Arc::new(AdvancedMockResolver {
        ext_a_url: None,
        fallback_url: None,
    }));
    let song = expired_song("https://example.com/expired.mp3", Some("missing-key"));

    let result = mux.load_song(&song).await;

    assert_err!(result);
    assert!(player.last_src.lock().unwrap().is_none());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_expired_cached_url_prefetch_next_song_falls_back_when_resolve_fails() {
    let tmp = TempDir::new("mux_expired_cached_prefetch").unwrap();
    write_complete_cache_entry(tmp.path(), "stable-key-3");
    let player = Arc::new(TrackingPlayer::new("tracking", "https://"));
    let mux = MuxPlayer::new_with_contexts(SubscriberList::new(), vec![player.clone()]);
    mux.set_audio_cache_context(Arc::new(DiskAudioCacheContext::new(
        tmp.path().to_path_buf(),
    )));
    mux.set_resolver(Arc::new(AdvancedMockResolver {
        ext_a_url: None,
        fallback_url: None,
    }));
    let song = expired_song("https://example.com/expired.mp3", Some("stable-key-3"));

    let result = mux.prefetch_next_song(&song).await;

    assert_ok!(result.as_ref());
    assert!(result.unwrap());
    assert_eq!(
        player.last_prefetch_src.lock().unwrap().as_deref(),
        Some("https://example.com/expired.mp3")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_cache_status_tracks_cached_and_clears() {
    let cache_dir = TempDir::new("mux_cache_status").unwrap();
    let url = "https://example.com/cached_status.mp3";
    write_complete_cache_entry(cache_dir.path(), url);
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![Arc::new(DummyAudioPlayerContext::new())],
    );
    mux.set_audio_cache_context(Arc::new(DiskAudioCacheContext::new(
        cache_dir.path().to_path_buf(),
    )));
    let song = Song {
        song: Some(InnerSong {
            id: Some("cached_status_song".to_string()),
            playback_url: Some(PlaybackUrl {
                url: url.to_string(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };

    assert_ok!(mux.load_song(&song).await);
    let active = mux.get_cache_status();
    let _ = mux.stop().await;
    let cleared = mux.get_cache_status();

    assert_eq!(active, "Cache: Cached");
    assert_eq!(cleared, "");
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_mux_player_cache_status_filters_by_active_key() {
    struct MockCacheContext {
        notifier: SubscriberList<(String, AudioCacheStatus)>,
    }

    impl AudioCacheContext for MockCacheContext {
        #[tracing::instrument(level = "debug", skip_all)]
        fn register_key(&self, _url: &str, _cache_key: &str) {}
        #[tracing::instrument(level = "debug", skip_all)]
        fn open_stream(
            &self,
            _url: &str,
            _decryption_key: Option<&str>,
        ) -> std::io::Result<Box<dyn types::player::CachedStream>> {
            Err(std::io::Error::other("unused"))
        }
        #[tracing::instrument(level = "debug", skip_all)]
        fn cache_status(
            &self,
            _url: &str,
            _cache_key: Option<&str>,
            _decryption_key: Option<&str>,
        ) -> AudioCacheStatus {
            AudioCacheStatus::Downloading
        }
        #[tracing::instrument(level = "debug", skip_all)]
        fn on_cache_status_changed(&self) -> Option<&SubscriberList<(String, AudioCacheStatus)>> {
            Some(&self.notifier)
        }
    }

    let notifier = SubscriberList::new();
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![Arc::new(DummyAudioPlayerContext::new())],
    );
    mux.set_audio_cache_context(Arc::new(MockCacheContext {
        notifier: notifier.clone(),
    }));
    let song = Song {
        song: Some(InnerSong {
            id: Some("active_key_song".to_string()),
            playback_url: Some(PlaybackUrl {
                url: "https://example.com/active.mp3".to_string(),
                cache_key: Some("active_key".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };

    assert_ok!(mux.load_song(&song).await);
    let initial = mux.get_cache_status();
    notifier.emit(("other_key".to_string(), AudioCacheStatus::Cached));
    let after_other = mux.get_cache_status();
    notifier.emit(("active_key".to_string(), AudioCacheStatus::Cached));
    let after_active = mux.get_cache_status();

    assert_eq!(initial, "Cache: Downloading");
    assert_eq!(after_other, "Cache: Downloading");
    assert_eq!(after_active, "Cache: Cached");
}

struct CountingRejectExtensionPlayer {
    id: String,
    can_play_calls: Arc<AtomicUsize>,
    accept_prefix: Option<String>,
}

impl CountingRejectExtensionPlayer {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(id: &str, accept_prefix: Option<&str>) -> Self {
        Self {
            id: id.to_string(),
            can_play_calls: Arc::new(AtomicUsize::new(0)),
            accept_prefix: accept_prefix.map(str::to_string),
        }
    }
}

#[async_trait]
impl AudioPlayerContext for CountingRejectExtensionPlayer {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_id(&self) -> &str { &self.id }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn can_play(&self, src: &ValidSrc<'_>) -> bool {
        self.can_play_calls.fetch_add(1, Ordering::SeqCst);
        self.accept_prefix
            .as_deref()
            .is_some_and(|prefix| src.inner().starts_with(prefix))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_src<'a>(
        &self,
        _src: ValidSrc<'a>,
        _events_tx: UnboundedSender<Event>,
    ) -> Result<(), PlayerError> {
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn play(&self) -> Result<(), PlayerError> { Ok(()) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn pause(&self) -> Result<(), PlayerError> { Ok(()) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn stop(&self) -> Result<(), PlayerError> { Ok(()) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn seek(&self, _pos: Duration) -> Result<(), PlayerError> { Ok(()) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_volume(&self, _volume: u8) -> Result<(), PlayerError> { Ok(()) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_volume(&self) -> Result<u8, PlayerError> { Ok(100) }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_current_pos(&self) -> Result<Duration, PlayerError> { Ok(Duration::ZERO) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_player_state(&self) -> Result<PlayerState, PlayerError> {
        Ok(PlayerState::Stopped)
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_load_song_does_not_retry_origin_player_already_rejected_in_rule_1() {
    let origin_player = Arc::new(CountingRejectExtensionPlayer::new(
        "extension:app.moosync.spotify",
        None,
    ));
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![Arc::new(RejectAudioPlayer), origin_player.clone()],
    );
    mux.set_resolver(Arc::new(AdvancedMockResolver {
        ext_a_url: None,
        fallback_url: None,
    }));
    let song = Song {
        song: Some(InnerSong {
            playback_url: Some(PlaybackUrl {
                url: "spotify:track:123".to_string(),
                ..Default::default()
            }),
            url: Some("spotify:track:123".to_string()),
            extension: Some("app.moosync.spotify".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let result = mux.load_song(&song).await;

    assert_err!(result);
    assert_eq!(origin_player.can_play_calls.load(Ordering::SeqCst), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_next_song_does_not_retry_origin_player_already_rejected_in_rule_1() {
    let origin_player = Arc::new(CountingRejectExtensionPlayer::new(
        "extension:app.moosync.spotify",
        None,
    ));
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![Arc::new(RejectAudioPlayer), origin_player.clone()],
    );
    mux.set_resolver(Arc::new(AdvancedMockResolver {
        ext_a_url: None,
        fallback_url: None,
    }));
    let song = Song {
        song: Some(InnerSong {
            playback_url: Some(PlaybackUrl {
                url: "spotify:track:123".to_string(),
                ..Default::default()
            }),
            url: Some("spotify:track:123".to_string()),
            extension: Some("app.moosync.spotify".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let result = mux.prefetch_next_song(&song).await;

    assert_err!(result);
    assert_eq!(origin_player.can_play_calls.load(Ordering::SeqCst), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_load_song_does_not_retry_other_extension_player_already_rejected_in_rule_1() {
    let origin_player = Arc::new(CountingRejectExtensionPlayer::new(
        "extension:origin_ext",
        None,
    ));
    let other_player = Arc::new(CountingRejectExtensionPlayer::new(
        "extension:other_ext",
        None,
    ));
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![
            Arc::new(RejectAudioPlayer),
            origin_player.clone(),
            other_player.clone(),
        ],
    );
    mux.set_resolver(Arc::new(AdvancedMockResolver {
        ext_a_url: None,
        fallback_url: None,
    }));
    let song = Song {
        song: Some(InnerSong {
            playback_url: Some(PlaybackUrl {
                url: "custom://track/1".to_string(),
                ..Default::default()
            }),
            url: Some("custom://track/1".to_string()),
            extension: Some("origin_ext".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let result = mux.load_song(&song).await;

    assert_err!(result);
    assert_eq!(origin_player.can_play_calls.load(Ordering::SeqCst), 1);
    assert_eq!(other_player.can_play_calls.load(Ordering::SeqCst), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_load_song_tries_origin_player_in_rule_3_when_rule_1_had_different_src() {
    let origin_player = Arc::new(CountingRejectExtensionPlayer::new(
        "extension:origin_ext",
        Some("custom://"),
    ));
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![Arc::new(RejectAudioPlayer), origin_player.clone()],
    );
    mux.set_resolver(Arc::new(AdvancedMockResolver {
        ext_a_url: None,
        fallback_url: None,
    }));
    let song = Song {
        song: Some(InnerSong {
            playback_url: Some(PlaybackUrl {
                url: "https://unplayable.example.com/a.mp3".to_string(),
                ..Default::default()
            }),
            url: Some("custom://track/1".to_string()),
            extension: Some("origin_ext".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let result = mux.load_song(&song).await;

    assert_ok!(result);
    assert_eq!(origin_player.can_play_calls.load(Ordering::SeqCst), 2);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_partially_cached_expired_url_falls_through_to_origin_player() {
    let tmp = TempDir::new("mux_partial_cached_expired").unwrap();
    let manager = Arc::new(CacheManager::new(tmp.path().to_path_buf()));
    let mut store = SparseCacheFile::open_or_create(manager, "partial-key-1", None).unwrap();
    store.write_chunk(0, b"partial").unwrap();
    store.meta.total_size = Some(u64::from(store.meta.chunk_size) * 2);
    assert!(!store.meta.check_complete());
    store.persist_meta().unwrap();
    let rodio_player = Arc::new(TrackingPlayer::new("rodio", "https://"));
    let origin_player = Arc::new(TrackingPlayer::new(
        "extension:app.moosync.spotify",
        "spotify:track:",
    ));
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![rodio_player.clone(), origin_player.clone()],
    );
    mux.set_audio_cache_context(Arc::new(DiskAudioCacheContext::new(
        tmp.path().to_path_buf(),
    )));
    mux.set_resolver(Arc::new(AdvancedMockResolver {
        ext_a_url: None,
        fallback_url: None,
    }));
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let mut playback_url = PlaybackUrl {
        url: "https://example.com/expired.m3u8".to_string(),
        expires_at: Some(Default::default()),
        decryption_key: None,
        cache_key: Some("partial-key-1".to_string()),
    };
    if let Some(ts) = playback_url.expires_at.as_mut() {
        ts.seconds = now_secs - 60;
    }
    let song = Song {
        song: Some(InnerSong {
            id: Some("app.moosync.spotify:spotify:track:abc".to_string()),
            extension: Some("app.moosync.spotify".to_string()),
            url: Some("spotify:track:abc".to_string()),
            playback_url: Some(playback_url),
            ..Default::default()
        }),
        ..Default::default()
    };

    let result = mux.load_song(&song).await;

    assert_ok!(result);
    assert_eq!(
        origin_player.last_src.lock().unwrap().as_deref(),
        Some("spotify:track:abc")
    );
    assert!(rodio_player.last_src.lock().unwrap().is_none());
}

struct MockCachedStream(std::io::Cursor<Vec<u8>>);

impl std::io::Read for MockCachedStream {
    #[tracing::instrument(level = "trace", skip_all)]
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> { self.0.read(buf) }
}

impl std::io::Seek for MockCachedStream {
    #[tracing::instrument(level = "trace", skip_all)]
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> { self.0.seek(pos) }
}

impl types::player::CachedStream for MockCachedStream {
    #[tracing::instrument(level = "trace", skip_all)]
    fn total_size(&self) -> Option<u64> { Some(self.0.get_ref().len() as u64) }
}

struct MockStreamAudioCache {
    already_cached: bool,
    open_calls: Arc<AtomicUsize>,
    bytes_to_serve: Vec<u8>,
}

impl types::player::AudioCacheContext for MockStreamAudioCache {
    #[tracing::instrument(level = "debug", skip_all)]
    fn register_key(&self, _url: &str, _cache_key: &str) {}

    #[tracing::instrument(level = "debug", skip_all)]
    fn open_stream(
        &self,
        _url: &str,
        _decryption_key: Option<&str>,
    ) -> std::io::Result<Box<dyn types::player::CachedStream>> {
        self.open_calls.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(MockCachedStream(std::io::Cursor::new(
            self.bytes_to_serve.clone(),
        ))))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn is_completely_cached(
        &self,
        _url: &str,
        _cache_key: Option<&str>,
        _decryption_key: Option<&str>,
    ) -> bool {
        self.already_cached
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_cache_song_skips_local_file() {
    let tmp = TempDir::new("mux_cache_local").unwrap();
    let local_file = tmp.path().join("track.mp3");
    std::fs::write(&local_file, b"audio").unwrap();
    let player = Arc::new(TrackingPlayer::new("rodio", "https://"));
    let mux = MuxPlayer::new_with_contexts(SubscriberList::new(), vec![player]);
    let open_calls = Arc::new(AtomicUsize::new(0));
    mux.set_audio_cache_context(Arc::new(MockStreamAudioCache {
        already_cached: false,
        open_calls: Arc::clone(&open_calls),
        bytes_to_serve: vec![],
    }));
    let song = Song {
        song: Some(InnerSong {
            id: Some("local-1".to_string()),
            path: Some(local_file.to_string_lossy().to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let outcome = mux.cache_song(&song).await.unwrap();

    assert_eq!(outcome, crate::mux_player::CacheSongOutcome::SkippedLocal);
    assert_eq!(open_calls.load(Ordering::SeqCst), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_cache_song_reports_already_cached() {
    let player = Arc::new(TrackingPlayer::new("rodio", "https://"));
    let mux = MuxPlayer::new_with_contexts(SubscriberList::new(), vec![player]);
    let open_calls = Arc::new(AtomicUsize::new(0));
    mux.set_audio_cache_context(Arc::new(MockStreamAudioCache {
        already_cached: true,
        open_calls: Arc::clone(&open_calls),
        bytes_to_serve: b"bytes".to_vec(),
    }));
    let song = expired_song("https://example.com/cached.mp3", Some("cache-key-1"));

    let outcome = mux.cache_song(&song).await.unwrap();

    assert_eq!(outcome, crate::mux_player::CacheSongOutcome::AlreadyCached);
    assert_eq!(open_calls.load(Ordering::SeqCst), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_cache_song_skips_resolver_when_stripped_song_id_is_cached() {
    struct KeyMatchingCache {
        cached_key: String,
        open_calls: Arc<AtomicUsize>,
    }

    impl types::player::AudioCacheContext for KeyMatchingCache {
        #[tracing::instrument(level = "debug", skip_all)]
        fn register_key(&self, _url: &str, _cache_key: &str) {}

        #[tracing::instrument(level = "debug", skip_all)]
        fn open_stream(
            &self,
            _url: &str,
            _decryption_key: Option<&str>,
        ) -> std::io::Result<Box<dyn types::player::CachedStream>> {
            self.open_calls.fetch_add(1, Ordering::SeqCst);
            Err(std::io::Error::other("unexpected open_stream"))
        }

        #[tracing::instrument(level = "debug", skip_all)]
        fn is_completely_cached(
            &self,
            _url: &str,
            cache_key: Option<&str>,
            _decryption_key: Option<&str>,
        ) -> bool {
            cache_key == Some(self.cached_key.as_str())
        }
    }

    struct PanicOnResolve;

    #[async_trait::async_trait]
    impl SourceResolver for PanicOnResolve {
        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn std::error::Error + Send + Sync>>
        {
            panic!("resolver should not be called for cached song id");
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve_fallback(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn std::error::Error + Send + Sync>>
        {
            panic!("fallback resolver should not be called for cached song id");
        }
    }

    let player = Arc::new(TrackingPlayer::new("rodio", "https://"));
    let mux = MuxPlayer::new_with_contexts(SubscriberList::new(), vec![player]);
    let open_calls = Arc::new(AtomicUsize::new(0));
    mux.set_resolver(Arc::new(PanicOnResolve));
    mux.set_audio_cache_context(Arc::new(KeyMatchingCache {
        cached_key: "youtube:abc123".to_string(),
        open_calls: Arc::clone(&open_calls),
    }));
    let song = Song {
        song: Some(InnerSong {
            id: Some("app.moosync.youtube.js:youtube:abc123".to_string()),
            extension: Some("app.moosync.youtube.js".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let outcome = mux.cache_song(&song).await.unwrap();

    assert_eq!(outcome, crate::mux_player::CacheSongOutcome::AlreadyCached);
    assert_eq!(open_calls.load(Ordering::SeqCst), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_cache_song_drains_remote_stream_when_uncached() {
    let player = Arc::new(TrackingPlayer::new("rodio", "https://"));
    let mux = MuxPlayer::new_with_contexts(SubscriberList::new(), vec![player]);
    let open_calls = Arc::new(AtomicUsize::new(0));
    mux.set_audio_cache_context(Arc::new(MockStreamAudioCache {
        already_cached: false,
        open_calls: Arc::clone(&open_calls),
        bytes_to_serve: b"remote-audio-payload".to_vec(),
    }));
    let song = Song {
        song: Some(InnerSong {
            id: Some("remote-1".to_string()),
            playback_url: Some(PlaybackUrl {
                url: "https://example.com/song.mp3".to_string(),
                expires_at: None,
                decryption_key: None,
                cache_key: Some("remote-key-1".to_string()),
            }),
            ..Default::default()
        }),
        ..Default::default()
    };

    let outcome = mux.cache_song(&song).await.unwrap();

    assert_eq!(outcome, crate::mux_player::CacheSongOutcome::Cached);
    assert_eq!(open_calls.load(Ordering::SeqCst), 1);
}

struct PrimaryFailFallbackOkResolver {
    fallback_url: String,
    primary_calls: Arc<AtomicUsize>,
    fallback_calls: Arc<AtomicUsize>,
}

#[async_trait]
impl SourceResolver for PrimaryFailFallbackOkResolver {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve(
        &self,
        _song: &Song,
        _is_prefetch: bool,
    ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn Error + Send + Sync>> {
        self.primary_calls.fetch_add(1, Ordering::SeqCst);
        Err(Box::new(PlayerError::NoSrcFound(Box::default())))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve_fallback(
        &self,
        _song: &Song,
        _is_prefetch: bool,
    ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn Error + Send + Sync>> {
        self.fallback_calls.fetch_add(1, Ordering::SeqCst);
        Ok(PlaybackDetailsRequestedResponse {
            url: self.fallback_url.clone(),
            ..Default::default()
        })
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_cache_song_uses_fallback_resolver_when_primary_fails() {
    let player = Arc::new(TrackingPlayer::new("rodio", "https://"));
    let mux = MuxPlayer::new_with_contexts(SubscriberList::new(), vec![player]);
    let open_calls = Arc::new(AtomicUsize::new(0));
    let primary_calls = Arc::new(AtomicUsize::new(0));
    let fallback_calls = Arc::new(AtomicUsize::new(0));
    mux.set_audio_cache_context(Arc::new(MockStreamAudioCache {
        already_cached: false,
        open_calls: Arc::clone(&open_calls),
        bytes_to_serve: b"fallback-audio-payload".to_vec(),
    }));
    mux.set_resolver(Arc::new(PrimaryFailFallbackOkResolver {
        fallback_url: "https://example.com/fallback.mp3".to_string(),
        primary_calls: Arc::clone(&primary_calls),
        fallback_calls: Arc::clone(&fallback_calls),
    }));
    let song = Song {
        song: Some(InnerSong {
            id: Some("taste-remote-1".to_string()),
            extension: Some("app.moosync.taste_explorer".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let outcome = mux.cache_song(&song).await.unwrap();

    assert_eq!(outcome, crate::mux_player::CacheSongOutcome::Cached);
    assert_eq!(primary_calls.load(Ordering::SeqCst), 1);
    assert_eq!(fallback_calls.load(Ordering::SeqCst), 1);
    assert_eq!(open_calls.load(Ordering::SeqCst), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_song_for_prefetch_uses_is_prefetch_and_fallback() {
    struct PrefetchFlagRecorder {
        resolve_flags: Mutex<Vec<bool>>,
        fallback_flags: Mutex<Vec<bool>>,
    }

    #[async_trait]
    impl SourceResolver for PrefetchFlagRecorder {
        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve(
            &self,
            _song: &Song,
            is_prefetch: bool,
        ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn Error + Send + Sync>> {
            self.resolve_flags.lock().unwrap().push(is_prefetch);
            Err("origin failed".into())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve_fallback(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn Error + Send + Sync>> {
            Err("unused".into())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve_fallback_excluding(
            &self,
            _song: &Song,
            is_prefetch: bool,
            _excluded_extensions: &[String],
        ) -> Result<FallbackResolution, Box<dyn Error + Send + Sync>> {
            self.fallback_flags.lock().unwrap().push(is_prefetch);
            Ok(FallbackResolution {
                extension: Some("app.moosync.apple.music".to_string()),
                response: PlaybackDetailsRequestedResponse {
                    url: "https://example.com/fallback.m3u8".to_string(),
                    cache_key: Some("apple_music:42".to_string()),
                    ..Default::default()
                },
            })
        }
    }

    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![Arc::new(DummyAudioPlayerContext::new())],
    );
    let resolver = Arc::new(PrefetchFlagRecorder {
        resolve_flags: Mutex::new(Vec::new()),
        fallback_flags: Mutex::new(Vec::new()),
    });
    mux.set_resolver(resolver.clone());
    let song = Song {
        song: Some(InnerSong {
            id: Some("yt_1".to_string()),
            extension: Some("app.moosync.youtube.js".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let details = mux.resolve_song_for_prefetch(&song).await;

    assert_ok!(details.as_ref());
    let pb = details.unwrap().playback_url.unwrap();
    assert_eq!(pb.url, "https://example.com/fallback.m3u8");
    assert_eq!(pb.cache_key.as_deref(), Some("apple_music:42"));
    assert_eq!(*resolver.resolve_flags.lock().unwrap(), vec![true]);
    assert_eq!(*resolver.fallback_flags.lock().unwrap(), vec![true]);
    assert!(!mux.get_resolver().is_resolving_active());
}
