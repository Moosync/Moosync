use std::{
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Duration,
};

use assertables::assert_ok;
use async_trait::async_trait;
use database::PlaybackSessionRecord;
use extensions_proto::moosync::types::{
    ExtensionManifest, HostPermission, ManifestPermissions, PlaybackDetailsRequestedResponse,
    PlayerState, WidevineConfig, player_event::Event as PlayerEvent,
    widevine_config::ServerCertificate,
};
use player::PlayerHandler;
use player_proto::moosync::types::RepeatMode;
use preferences::keys::{AUTOPLAY_WEIGHT, CLEAR_QUEUE, DISABLE_AUTOPLAY};
use preferences_proto::moosync::types::{PreferenceItem, PreferenceValue, preference_value};
use rstest::{fixture, rstest};
use songs_proto::moosync::types::{InnerSong, PlaybackSource, PlaybackUrl, Song, SongType};
use tempdir::TempDir;
use tokio::sync::mpsc::UnboundedSender;
use tracing_test::traced_test;
#[cfg(target_os = "android")]
use types::android::AndroidJNIContext;
use types::{
    player::{AudioPlayerContext, PlayerError, ValidSrc},
    plugin::PluginContext,
};

use crate::{
    StateManager,
    hooks::{
        Hook,
        player::{PlayerHook, validate_widevine_hosts},
    },
};

struct TestSmContext {
    pub _temp_dir: TempDir,
    pub sm: StateManager,
}

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
fn sm_context() -> TestSmContext {
    let temp_dir = TempDir::new("moosync_sm_player_hook_test").expect("failed to create temp dir");
    let test_dir = temp_dir.path().to_path_buf();
    let context = PluginContext {
        data_dir: test_dir.clone(),
        cache_dir: test_dir.clone(),
        tmp_dir: test_dir.clone(),
        #[cfg(target_os = "android")]
        android_context: types::android::AndroidJNIContext::default(),
    };
    let sm = StateManager::new_with_context(context).expect("failed to create state manager");
    TestSmContext {
        _temp_dir: temp_dir,
        sm,
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_hook_on_startup(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let hook = PlayerHook::new();

    assert_ok!(hook.on_startup(&sm).await);

    let player_handler = sm.plugins.get::<PlayerHandler>();
    let test_song = Song {
        song: Some(InnerSong {
            id: Some("hook_test_song".to_string()),
            title: Some("Resolver Test".to_string()),
            path: Some("/test/resolver.mp3".to_string()),
            r#type: SongType::Local.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    player_handler.play_now(vec![test_song]).await;
    player_handler.set_volume(55).await;
    player_handler.seek(Duration::from_secs(12)).await;
    let _ = player_handler.pause().await;
    let current_song = player_handler.player_data.current_song();
    assert!(current_song.is_some());
    assert_eq!(
        current_song.unwrap().song.as_ref().unwrap().id.as_deref(),
        Some("hook_test_song")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_hook_on_exit_clear_queue_enabled(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let hook = PlayerHook::new();
    let preference_config = sm.get_preference_config();
    let player_handler = sm.plugins.get::<PlayerHandler>();

    preference_config
        .save(PreferenceItem {
            id: CLEAR_QUEUE.id.clone(),
            value: Some(PreferenceValue {
                value: Some(preference_value::Value::BoolValue(true)),
            }),
            ..CLEAR_QUEUE.clone()
        })
        .unwrap();

    let test_song_1 = Song {
        song: Some(InnerSong {
            id: Some("song_1".to_string()),
            title: Some("Title 1".to_string()),
            path: Some("/test/1.mp3".to_string()),
            r#type: SongType::Local.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let test_song_2 = Song {
        song: Some(InnerSong {
            id: Some("song_2".to_string()),
            title: Some("Title 2".to_string()),
            path: Some("/test/2.mp3".to_string()),
            r#type: SongType::Local.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    player_handler
        .add_to_queue(vec![test_song_1, test_song_2])
        .await;
    assert_eq!(player_handler.player_data.get_queue().len(), 2);

    assert_ok!(hook.on_exit(&sm).await);

    assert!(player_handler.player_data.get_queue().is_empty());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_hook_on_exit_clear_queue_disabled(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let hook = PlayerHook::new();
    let preference_config = sm.get_preference_config();
    let player_handler = sm.plugins.get::<PlayerHandler>();

    preference_config
        .save(PreferenceItem {
            id: CLEAR_QUEUE.id.clone(),
            value: Some(PreferenceValue {
                value: Some(preference_value::Value::BoolValue(false)),
            }),
            ..CLEAR_QUEUE.clone()
        })
        .unwrap();

    let test_song = Song {
        song: Some(InnerSong {
            id: Some("song_1".to_string()),
            title: Some("Title 1".to_string()),
            path: Some("/test/1.mp3".to_string()),
            r#type: SongType::Local.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    player_handler.add_to_queue(vec![test_song]).await;
    assert_eq!(player_handler.player_data.get_queue().len(), 1);

    assert_ok!(hook.on_exit(&sm).await);

    assert_eq!(player_handler.player_data.get_queue().len(), 1);
}

struct CustomSchemePlayer {
    volume: AtomicU8,
    state: RwLock<PlayerState>,
}

#[async_trait::async_trait]
impl AudioPlayerContext for CustomSchemePlayer {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_id(&self) -> &str { "extension:custom_ext" }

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
    async fn set_volume(&self, volume: u8) -> Result<(), PlayerError> {
        self.volume.store(volume, Ordering::SeqCst);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_volume(&self) -> Result<u8, PlayerError> { Ok(self.volume.load(Ordering::SeqCst)) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn seek(&self, _pos: Duration) -> Result<(), PlayerError> { Ok(()) }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_current_pos(&self) -> Result<Duration, PlayerError> { Ok(Duration::ZERO) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_player_state(&self) -> Result<PlayerState, PlayerError> {
        Ok(*self.state.read().unwrap())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn can_play(&self, src: &ValidSrc<'_>) -> bool {
        src.inner().starts_with("custom_scheme://")
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_src<'a>(
        &self,
        _src: ValidSrc<'a>,
        _events_tx: UnboundedSender<PlayerEvent>,
    ) -> Result<(), PlayerError> {
        *self.state.write().unwrap() = PlayerState::Playing;
        Ok(())
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_hook_dynamic_extension_player(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let hook = PlayerHook::new();
    assert_ok!(hook.on_startup(&sm).await);

    let player_handler = sm.plugins.get::<PlayerHandler>();

    let custom_song = Song {
        song: Some(InnerSong {
            id: Some("custom_stream_song".to_string()),
            title: Some("Custom Stream".to_string()),
            playback_url: Some(songs_proto::moosync::types::PlaybackUrl {
                url: "custom_scheme://track/123".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };

    let player = Arc::new(CustomSchemePlayer {
        volume: AtomicU8::new(100),
        state: RwLock::new(PlayerState::Stopped),
    });

    player_handler.add_context(player);
    assert!(
        player_handler
            .get_player_ids()
            .contains(&"extension:custom_ext".to_string())
    );

    player_handler.play_now(vec![custom_song]).await;
    let current = player_handler.player_data.current_song();
    assert!(current.is_some());
    assert_eq!(
        current.unwrap().song.unwrap().id,
        Some("custom_stream_song".to_string())
    );

    player_handler.remove_context("extension:custom_ext");
    assert!(
        !player_handler
            .get_player_ids()
            .contains(&"extension:custom_ext".to_string())
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_hook_autoplay_preferences(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let hook = PlayerHook::new();
    assert_ok!(hook.on_startup(&sm).await);

    let preference_config = sm.get_preference_config();
    let player_handler = sm.plugins.get::<PlayerHandler>();

    preference_config
        .save(PreferenceItem {
            id: DISABLE_AUTOPLAY.id.clone(),
            value: Some(PreferenceValue {
                value: Some(preference_value::Value::BoolValue(true)),
            }),
            ..DISABLE_AUTOPLAY.clone()
        })
        .unwrap();

    preference_config
        .save(PreferenceItem {
            id: AUTOPLAY_WEIGHT.id.clone(),
            value: Some(PreferenceValue {
                value: Some(preference_value::Value::NumberValue(80.0)),
            }),
            ..AUTOPLAY_WEIGHT.clone()
        })
        .unwrap();

    assert!(player_handler.autoplay.get_queue().is_empty());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_hook_reloads_initial_song_on_extensions_updated(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let player_handler = sm.plugins.get::<PlayerHandler>();
    let queued_song = Song {
        song: Some(InnerSong {
            id: Some("ext_startup_song".to_string()),
            title: Some("Startup Extension Song".to_string()),
            url: Some("ext://track/1".to_string()),
            extension: Some("custom_ext".to_string()),
            r#type: SongType::Spotify.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    player_handler.player_data.clear_and_set(vec![queued_song]);

    let hook = PlayerHook::new();
    assert_ok!(hook.on_startup(&sm).await);
    tokio::time::sleep(Duration::from_millis(50)).await;

    let loading_emitted = Arc::new(AtomicBool::new(false));
    let loading_emitted_clone = Arc::clone(&loading_emitted);
    player_handler
        .player_data
        .on_player_event
        .listen(move |event| {
            if matches!(event.event, Some(PlayerEvent::Loading(_))) {
                loading_emitted_clone.store(true, Ordering::SeqCst);
            }
        });

    sm.get_extension_handler().trigger_extensions_updated();
    tokio::time::timeout(Duration::from_secs(1), async {
        while !loading_emitted.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("load_initial_song did not retry when extensions updated");
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_hook_coalesces_extensions_updated_without_pausing_playing(
    sm_context: TestSmContext,
) {
    struct LocalCustomPlayer {
        state: RwLock<PlayerState>,
    }

    #[async_trait]
    impl AudioPlayerContext for LocalCustomPlayer {
        #[tracing::instrument(level = "debug", skip_all)]
        fn get_id(&self) -> &str { "test:custom_ext" }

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
        async fn seek(&self, _pos: Duration) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        fn get_current_pos(&self) -> Result<Duration, PlayerError> { Ok(Duration::ZERO) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn get_player_state(&self) -> Result<PlayerState, PlayerError> {
            Ok(*self.state.read().unwrap())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn can_play(&self, src: &ValidSrc<'_>) -> bool {
            src.inner().starts_with("custom_scheme://")
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn set_src<'a>(
            &self,
            _src: ValidSrc<'a>,
            _events_tx: UnboundedSender<PlayerEvent>,
        ) -> Result<(), PlayerError> {
            *self.state.write().unwrap() = PlayerState::Paused;
            Ok(())
        }
    }

    let TestSmContext { sm, .. } = sm_context;
    let player_handler = sm.plugins.get::<PlayerHandler>();
    player_handler.add_context(Arc::new(LocalCustomPlayer {
        state: RwLock::new(PlayerState::Stopped),
    }));
    let queued_song = Song {
        song: Some(InnerSong {
            id: Some("custom_startup_song".to_string()),
            title: Some("Startup Custom Song".to_string()),
            playback_url: Some(PlaybackUrl {
                url: "custom_scheme://track/42".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    player_handler.player_data.clear_and_set(vec![queued_song]);

    let hook = PlayerHook::new();
    assert_ok!(hook.on_startup(&sm).await);
    sm.get_extension_handler().trigger_extensions_updated();
    tokio::time::timeout(Duration::from_secs(1), async {
        while player_handler.get_player_state().await != PlayerState::Paused as i32 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("initial song should transition to Paused after startup load");

    assert_ok!(player_handler.play().await);
    let reload_after_play = Arc::new(AtomicBool::new(false));
    let reload_after_play_clone = Arc::clone(&reload_after_play);
    player_handler
        .player_data
        .on_player_event
        .listen(move |event| {
            if matches!(
                event.event,
                Some(PlayerEvent::Loading(_)) | Some(PlayerEvent::Pause(true))
            ) {
                reload_after_play_clone.store(true, Ordering::SeqCst);
            }
        });

    for _ in 0..5 {
        sm.get_extension_handler().trigger_extensions_updated();
    }
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert!(!reload_after_play.load(Ordering::SeqCst));
    assert_eq!(
        player_handler.get_player_state().await,
        PlayerState::Playing as i32
    );
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_extract_youtube_video_id_from_html_prefers_video_renderer() {
    let html = r#"
        {"videoId":"short"}
        {"videoId":"fallback123"}
        {"videoRenderer":{"videoId":"IdByOJh71Ik","title":{}}}
    "#;

    let result = super::player::extract_youtube_video_id_from_html(html);

    assert_eq!(result.as_deref(), Some("IdByOJh71Ik"));
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_extract_youtube_video_id_from_html_falls_back_to_plain_video_id() {
    let html = r#"{"other":"value","videoId":"bad"}{"videoId":"R-dXS5TI_dQ"}"#;

    let result = super::player::extract_youtube_video_id_from_html(html);

    assert_eq!(result.as_deref(), Some("R-dXS5TI_dQ"));
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_build_youtube_lookup_song_sets_youtube_metadata() {
    let song = Song {
        song: Some(InnerSong {
            id: Some("spotify_free:track:abc".to_string()),
            title: Some("Kun Faya Kun".to_string()),
            r#type: SongType::Url.into(),
            extension: Some("app.moosync.spotify_free".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let lookup = super::player::build_youtube_lookup_song(&song, "IdByOJh71Ik");
    let inner = lookup.song.unwrap();

    assert_eq!(inner.id.as_deref(), Some("IdByOJh71Ik"));
    assert_eq!(
        inner.url.as_deref(),
        Some("https://www.youtube.com/watch?v=IdByOJh71Ik")
    );
    assert_eq!(inner.extension, None);
    assert_eq!(inner.r#type, SongType::Url as i32);
}

#[rstest]
#[case(
    "https://lic.allowed.com/wv",
    Some("https://cert.allowed.com/cert"),
    true
)]
#[case("https://evil.example.com/wv", None, false)]
#[case(
    "https://lic.allowed.com/wv",
    Some("https://evil.example.com/cert"),
    false
)]
#[case("not-a-valid-url", None, false)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_validate_widevine_hosts_enforces_manifest_permissions(
    #[case] license_url: &str,
    #[case] cert_url: Option<&str>,
    #[case] expected: bool,
) {
    let manifest = ExtensionManifest {
        package_name: "test.ext".to_string(),
        permissions: Some(ManifestPermissions {
            hosts: vec![HostPermission {
                host: "*.allowed.com".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        }),
        ..Default::default()
    };
    let resp = PlaybackDetailsRequestedResponse {
        url: "https://cdn.example.com/track.m3u8".to_string(),
        widevine: Some(WidevineConfig {
            license_url: license_url.to_string(),
            server_certificate: cert_url
                .map(|url| ServerCertificate::ServerCertificateUrl(url.to_string())),
            ..Default::default()
        }),
        ..Default::default()
    };

    let allowed = validate_widevine_hosts(&manifest, &resp);

    assert_eq!(allowed, expected);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_validate_widevine_hosts_allows_clear_response() {
    let manifest = ExtensionManifest::default();
    let resp = PlaybackDetailsRequestedResponse {
        url: "https://cdn.example.com/track.mp3".to_string(),
        widevine: None,
        ..Default::default()
    };

    let allowed = validate_widevine_hosts(&manifest, &resp);

    assert!(allowed);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_hook_on_startup_prunes_suppressed_autoplay_queue(sm_context: TestSmContext) {
    let TestSmContext {
        _temp_dir,
        sm: state_manager,
    } = sm_context;
    let keep_song = Song {
        song: Some(InnerSong {
            id: Some("ap_keep".to_string()),
            title: Some("Keep Autoplay".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let drop_song = Song {
        song: Some(InnerSong {
            id: Some("ap_drop".to_string()),
            title: Some("Dismissed Autoplay".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let seed_song = Song {
        song: Some(InnerSong {
            id: Some("seed_hist_1".to_string()),
            title: Some("Seed History".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let database = state_manager.get_database();
    database
        .set_song_feedback(&drop_song, -1, 1000)
        .await
        .unwrap();
    database
        .record_playback_session(PlaybackSessionRecord {
            song: &seed_song,
            started_at: 900,
            listened_seconds: 120.0,
            completed: true,
            skipped: false,
            source: PlaybackSource::Manual,
            session_id: Some(1),
            replayed: false,
        })
        .await
        .unwrap();
    state_manager
        .plugins
        .get::<PlayerHandler>()
        .player_data
        .set_autoplay_queue(vec![keep_song, drop_song]);
    drop(state_manager);

    let test_dir = _temp_dir.path().to_path_buf();
    let restarted = StateManager::new_with_context(PluginContext {
        data_dir: test_dir.clone(),
        cache_dir: test_dir.clone(),
        tmp_dir: test_dir,
        #[cfg(target_os = "android")]
        android_context: AndroidJNIContext::default(),
    })
    .expect("failed to restart state manager");
    let hook = PlayerHook::new();

    assert_ok!(hook.on_startup(&restarted).await);
    let remaining = restarted.get_player_handler().autoplay.get_queue();
    assert_eq!(remaining.len(), 1);
    assert_eq!(
        remaining[0].song.as_ref().and_then(|s| s.id.as_deref()),
        Some("ap_keep")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_hook_emits_repeat_mode_changed_listener(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let player_handler = sm.plugins.get::<PlayerHandler>();
    let hook = PlayerHook::new();
    assert_ok!(hook.on_startup(&sm).await);
    let observed = Arc::new(Mutex::new(Vec::new()));
    let observed_clone = Arc::clone(&observed);
    let _guard = player_handler
        .player_data
        .on_repeat_changed
        .listen(move |mode| {
            observed_clone.lock().unwrap().push(mode);
        });

    player_handler
        .player_data
        .set_repeat_mode(RepeatMode::RepeatOnce);
    tokio::time::sleep(Duration::from_millis(20)).await;

    assert_eq!(*observed.lock().unwrap(), vec![RepeatMode::RepeatOnce]);
}
