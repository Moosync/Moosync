use std::{fs, sync::Arc, time::Duration};

use assertables::{assert_is_empty, assert_len_eq_x, assert_none, assert_ok, assert_some_eq_x};
use extensions::{ExtensionError, MANIFEST_FILE, RegistryKeyStorage, ReplyHandler};
use extensions_proto::moosync::types::{
    AddToQueueRequest, DeletePlaylistRequest, ExtensionAccountDetail, ExtensionManifest,
    ExtensionProviderScope, GetRepeatModeRequest, GetSettingRequest, ListAllAccountsRequest,
    ListProvidersRequest, ListSettingsRequest, MoveQueueItemRequest, PlayRequest, PlaySongRequest,
    PlayerState, PreloadSongsRequest, RemoveFromPlaylistRequest, RemoveFromQueueRequest,
    RenamePlaylistRequest,
    ResetSettingRequest, ScopePermission, SeekRequest, SetRepeatRequest, SetSettingRequest,
    SetVolumeRequest, SystemTimeRequest, TriggerScanRequest,
};
use player_proto::moosync::types::RepeatMode;
use preferences::keys::{ALL_PREFERENCES, LOG_LEVEL};
use preferences_proto::moosync::types::{
    PreferenceItem, PreferenceType, PreferenceValue, preference_value::Value as PreferenceRawValue,
};
use prost::Message;
use rstest::{fixture, rstest};
use songs_proto::moosync::types::{
    Album, GetSongOptions, InnerSong, Playlist, SearchableSong, Song,
};
use tempdir::TempDir;
use tokio::time::{Instant, sleep};
use tracing_test::traced_test;
use types::{plugin::PluginContext, prelude::SongsExt};

use crate::{
    StateManager, hooks::registries::PrefsRegistryKeyStorage, network::NetworkStatusProvider,
    reply_handler::StateReplyHandler,
};

struct TestReplyContext {
    pub _temp_dir: TempDir,
    pub sm: StateManager,
    pub handler: StateReplyHandler,
}

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
fn reply_context() -> TestReplyContext {
    let temp_dir = TempDir::new("moosync_sm_reply_test").expect("failed to create temp dir");
    let test_dir = temp_dir.path().to_path_buf();

    let context = PluginContext {
        data_dir: test_dir.clone(),
        cache_dir: test_dir.clone(),
        tmp_dir: test_dir.clone(),
        #[cfg(target_os = "android")]
        android_context: types::android::AndroidJNIContext::default(),
    };

    let sm = StateManager::new_with_context(context).expect("failed to create state manager");
    let handler = StateReplyHandler::new(sm.clone());
    TestReplyContext {
        _temp_dir: temp_dir,
        sm,
        handler,
    }
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_get_app_version(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;

    let version = tokio::task::spawn_blocking(move || handler.get_app_version("pkg"))
        .await
        .unwrap();

    assert_ok!(version.as_ref());
    assert!(!version.unwrap().is_empty());
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_get_player_state(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;

    let state = tokio::task::spawn_blocking(move || handler.get_player_state("pkg"))
        .await
        .unwrap();

    assert_ok!(state.as_ref());
    assert_eq!(
        state.unwrap(),
        extensions_proto::moosync::types::PlayerState::Stopped as i32
    );
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_get_volume(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;

    let volume = tokio::task::spawn_blocking(move || handler.get_volume("pkg"))
        .await
        .unwrap();

    assert_ok!(volume.as_ref());
    assert_eq!(volume.unwrap(), 100.0);
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_get_time(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;

    let time = tokio::task::spawn_blocking(move || handler.get_time("pkg"))
        .await
        .unwrap();

    assert_ok!(time.as_ref());
    assert_eq!(time.unwrap(), 0.0);
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_get_current_song_when_empty(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;

    let song = tokio::task::spawn_blocking(move || handler.get_current_song("pkg"))
        .await
        .unwrap();

    assert_ok!(song.as_ref());
    assert_none!(song.unwrap());
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_get_queue_when_empty(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;

    let queue = tokio::task::spawn_blocking(move || handler.get_queue("pkg"))
        .await
        .unwrap();

    assert_ok!(queue.as_ref());
    assert_is_empty!(&queue.unwrap().0);
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_set_and_get_preference(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;
    let pref_val = extensions_proto::struct_proto::google::protobuf::Value {
        kind: Some(
            extensions_proto::struct_proto::google::protobuf::value::Kind::StringValue(
                "test_val".to_string(),
            ),
        ),
    };
    let pref_clone = pref_val.clone();

    let loaded = tokio::task::spawn_blocking(move || {
        handler.set_preference("pkg", "my_key", pref_clone).unwrap();
        handler.get_preference("pkg", "my_key")
    })
    .await
    .unwrap();

    assert_ok!(loaded.as_ref());
    assert_eq!(loaded.unwrap().unwrap().kind, pref_val.kind);
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_set_and_get_secure(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;
    let sec_val = extensions_proto::struct_proto::google::protobuf::Value {
        kind: Some(
            extensions_proto::struct_proto::google::protobuf::value::Kind::StringValue(
                "secret_123".to_string(),
            ),
        ),
    };
    let sec_clone = sec_val.clone();

    let loaded = tokio::task::spawn_blocking(move || {
        handler.set_secure("pkg", "sec_key", sec_clone).unwrap();
        handler.get_secure("pkg", "sec_key")
    })
    .await
    .unwrap();

    assert_ok!(loaded.as_ref());
    assert_eq!(loaded.unwrap().unwrap().kind, sec_val.kind);
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_registry_key_store_uses_secure_storage(reply_context: TestReplyContext) {
    if std::process::Command::new("gpg")
        .arg("--version")
        .output()
        .is_err()
    {
        return;
    }

    let TestReplyContext { _temp_dir, sm, .. } = reply_context;
    let gnupg = _temp_dir.path().join("gnupg_sec_store");
    std::fs::create_dir_all(&gnupg).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&gnupg, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let cfg = _temp_dir.path().join("sec_store.cfg");
    std::fs::write(
        &cfg,
        "%no-protection\nKey-Type: eddsa\nKey-Curve: ed25519\nName-Real: Moosync\nName-Email: sec@moosync.app\n%commit\n",
    )
    .unwrap();
    assert!(
        std::process::Command::new("gpg")
            .env("GNUPGHOME", &gnupg)
            .args(["--batch", "--gen-key", cfg.to_str().unwrap()])
            .output()
            .unwrap()
            .status
            .success()
    );
    let pub_key = std::process::Command::new("gpg")
        .env("GNUPGHOME", &gnupg)
        .args(["--batch", "--armor", "--export"])
        .output()
        .unwrap()
        .stdout;

    let store = PrefsRegistryKeyStorage(sm.get_preference_config().inner.clone());
    let url = "https://secure-registry.example/manifest.pb";
    store.set_registry_key(url, &pub_key).unwrap();

    assert_eq!(store.get_registry_key(url).unwrap().unwrap(), pub_key);
    assert_eq!(store.list_registry_keys().unwrap(), vec![pub_key]);
    assert!(!_temp_dir.path().join("registry_keys").exists());
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_add_and_get_songs(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;
    let song = Song {
        song: Some(InnerSong {
            id: Some("rep_song_1".to_string()),
            title: Some("Reply Song".to_string()),
            path: Some("/music/rep.mp3".to_string()),
            duration: Some(songs_proto::duration_proto::google::protobuf::Duration {
                seconds: 120,
                nanos: 0,
            }),
            r#type: songs_proto::moosync::types::SongType::Local as i32,
            ..Default::default()
        }),
        ..Default::default()
    };

    let result = tokio::task::spawn_blocking(move || {
        let inserted = handler.add_songs("pkg", vec![song]).unwrap();
        let fetched = handler.get_song(
            "pkg",
            GetSongOptions {
                song: Some(SearchableSong {
                    id: Some("rep_song_1".to_string()),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        (inserted, fetched)
    })
    .await
    .unwrap();

    assert_len_eq_x!(&result.0, 1);
    assert_ok!(result.1.as_ref());
    let fetched = result.1.unwrap();
    assert_len_eq_x!(&fetched, 1);
    assert_some_eq_x!(fetched[0].get_id(), "rep_song_1");
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_update_song(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;
    let song = Song {
        song: Some(InnerSong {
            id: Some("rep_song_update".to_string()),
            title: Some("Original Title".to_string()),
            path: Some("/music/rep_update.mp3".to_string()),
            duration: Some(songs_proto::duration_proto::google::protobuf::Duration {
                seconds: 120,
                nanos: 0,
            }),
            r#type: songs_proto::moosync::types::SongType::Local as i32,
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut updated = song.clone();
    updated.song.as_mut().unwrap().title = Some("Updated Title".to_string());

    let result = tokio::task::spawn_blocking(move || {
        handler.add_songs("pkg", vec![song]).unwrap();
        handler.update_song("pkg", updated)
    })
    .await
    .unwrap();

    assert_ok!(result);
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_remove_song(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;
    let song = Song {
        song: Some(InnerSong {
            id: Some("rep_song_remove".to_string()),
            title: Some("Remove Song".to_string()),
            path: Some("/music/rep_remove.mp3".to_string()),
            duration: Some(songs_proto::duration_proto::google::protobuf::Duration {
                seconds: 120,
                nanos: 0,
            }),
            r#type: songs_proto::moosync::types::SongType::Local as i32,
            ..Default::default()
        }),
        ..Default::default()
    };
    let song_clone = song.clone();

    let result = tokio::task::spawn_blocking(move || {
        handler.add_songs("pkg", vec![song]).unwrap();
        handler.remove_song("pkg", song_clone)
    })
    .await
    .unwrap();

    assert_ok!(result);
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_add_playlist(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;
    let playlist = Playlist {
        playlist_name: "Reply Playlist".to_string(),
        ..Default::default()
    };

    let pl_res = tokio::task::spawn_blocking(move || handler.add_playlist("pkg", playlist))
        .await
        .unwrap();

    assert_ok!(pl_res.as_ref());
    assert!(!pl_res.unwrap().is_empty());
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_add_to_playlist(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;
    let playlist = Playlist {
        playlist_name: "Reply Playlist With Songs".to_string(),
        ..Default::default()
    };
    let song = Song {
        song: Some(InnerSong {
            id: Some("pl_song_1".to_string()),
            title: Some("Playlist Song".to_string()),
            path: Some("/music/pl_song.mp3".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let result = tokio::task::spawn_blocking(move || {
        let pl_id = handler.add_playlist("pkg", playlist).unwrap();
        handler.add_to_playlist("pkg", pl_id, vec![song])
    })
    .await
    .unwrap();

    assert_ok!(result);
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_get_entity(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;

    let result =
        tokio::task::spawn_blocking(move || handler.get_albums("pkg", Album::default(), false))
            .await
            .unwrap();

    assert_ok!(result);
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_register_oauth(reply_context: TestReplyContext) {
    let TestReplyContext { handler, sm, .. } = reply_context;

    let res = tokio::task::spawn_blocking(move || {
        handler.register_oauth("test_pkg", "moosync://callback".to_string())
    })
    .await
    .unwrap();

    assert_ok!(res);
    assert_eq!(
        sm.get_oauth_manager().find_package_for_host("callback"),
        Some("test_pkg".to_string())
    );
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_set_account(reply_context: TestReplyContext) {
    let TestReplyContext { handler, sm, .. } = reply_context;
    let received = std::sync::Arc::new(std::sync::Mutex::new(None));
    let received_clone = received.clone();

    let ext_handler = sm.get_extension_handler();
    let _sub = ext_handler.on_accounts_updated.listen(move |acc| {
        *received_clone.lock().unwrap() = acc;
    });

    let account = extensions_proto::moosync::types::ExtensionAccountDetail {
        id: "my_account".to_string(),
        package_name: "test_pkg".to_string(),
        name: "My Account".to_string(),
        logged_in: true,
        ..Default::default()
    };

    let res = tokio::task::spawn_blocking(move || handler.set_account("test_pkg", account))
        .await
        .unwrap();

    // Extension test_pkg is not installed so get_extension fails
    assert!(res.is_err());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_open_external_url(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;

    let res = tokio::task::spawn_blocking(move || {
        handler.open_external_url("test_pkg", "https://moosync.app".to_string())
    })
    .await
    .unwrap();

    assert_ok!(res);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_extensions_updated(reply_context: TestReplyContext) {
    let TestReplyContext { handler, sm, .. } = reply_context;
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let _sub = sm
        .get_extension_handler()
        .on_extensions_updated
        .listen(move |_| {
            let _ = tx.try_send(());
        });

    let res = tokio::task::spawn_blocking(move || handler.extensions_updated("test_pkg"))
        .await
        .unwrap();

    assert_ok!(res);
    let received = tokio::time::timeout(std::time::Duration::from_millis(500), rx.recv()).await;
    assert!(received.is_ok());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_get_runtime_handle(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;

    let handle = handler.get_runtime_handle();

    assert!(handle.is_some());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_register_and_unregister_user_preference(
    reply_context: TestReplyContext,
) {
    let TestReplyContext { handler, .. } = reply_context;
    let handler = std::sync::Arc::new(handler);

    let reg_res = tokio::task::spawn_blocking({
        let handler = handler.clone();
        move || handler.register_user_preference("test_pkg", vec![])
    })
    .await
    .unwrap();
    assert!(reg_res.is_err());

    let unreg_res = tokio::task::spawn_blocking(move || {
        handler.unregister_user_preference("test_pkg", vec!["pref1".to_string()])
    })
    .await
    .unwrap();
    assert!(unreg_res.is_err());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_set_and_get_cache(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;
    let handler = std::sync::Arc::new(handler);

    let expiry = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;

    let set_res = tokio::task::spawn_blocking({
        let handler = handler.clone();
        move || handler.set_cache("test_ext", "key1", b"cache_val".to_vec(), Some(expiry))
    })
    .await
    .unwrap();
    assert_ok!(set_res);

    let get_res = tokio::task::spawn_blocking({
        let handler = handler.clone();
        move || handler.get_cache("test_ext", "key1")
    })
    .await
    .unwrap();
    assert_ok!(&get_res);
    assert_eq!(get_res.unwrap(), Some(b"cache_val".to_vec()));

    let miss_res =
        tokio::task::spawn_blocking(move || handler.get_cache("test_ext", "nonexistent"))
            .await
            .unwrap();
    assert_ok!(&miss_res);
    assert_eq!(miss_res.unwrap(), None);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_cache_expiry(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;
    let handler = std::sync::Arc::new(handler);

    let set_res = tokio::task::spawn_blocking({
        let handler = handler.clone();
        move || handler.set_cache("test_ext", "expired_key", b"old_val".to_vec(), Some(0))
    })
    .await
    .unwrap();
    assert_ok!(set_res);

    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;

    let get_res = tokio::task::spawn_blocking(move || handler.get_cache("test_ext", "expired_key"))
        .await
        .unwrap();
    assert_ok!(&get_res);
    assert_eq!(get_res.unwrap(), None);
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_player_getters_when_active(reply_context: TestReplyContext) {
    let TestReplyContext { sm, handler, .. } = reply_context;
    let handler = Arc::new(handler);
    let player = sm.get_player_handler();
    let song1 = Song {
        song: Some(InnerSong {
            id: Some("reply_song_1".to_string()),
            title: Some("Reply Song 1".to_string()),
            playback_url: Some(songs_proto::moosync::types::PlaybackUrl {
                url: "https://example.com/reply1".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    let song2 = Song {
        song: Some(InnerSong {
            id: Some("reply_song_2".to_string()),
            title: Some("Reply Song 2".to_string()),
            playback_url: Some(songs_proto::moosync::types::PlaybackUrl {
                url: "https://example.com/reply2".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    player.play_now(vec![song1, song2]).await;
    player.set_volume(72).await;
    player.seek(Duration::from_secs(18)).await;

    let h1 = handler.clone();
    let current_song = tokio::task::spawn_blocking(move || h1.get_current_song("pkg"))
        .await
        .unwrap()
        .unwrap();
    let h2 = handler.clone();
    let state = tokio::task::spawn_blocking(move || h2.get_player_state("pkg"))
        .await
        .unwrap()
        .unwrap();
    let h3 = handler.clone();
    let volume = tokio::task::spawn_blocking(move || h3.get_volume("pkg"))
        .await
        .unwrap()
        .unwrap();
    let h4 = handler.clone();
    let time = tokio::task::spawn_blocking(move || h4.get_time("pkg"))
        .await
        .unwrap()
        .unwrap();
    let (queue, idx) = tokio::task::spawn_blocking(move || handler.get_queue("pkg"))
        .await
        .unwrap()
        .unwrap();

    assert_some_eq_x!(
        current_song
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "reply_song_1"
    );
    assert_eq!(state, PlayerState::Playing as i32);
    assert_eq!(volume, 72.0);
    assert!(time >= 18.0);
    assert_len_eq_x!(&queue, 2);
    assert_eq!(idx, 0);
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_system_time(reply_context: TestReplyContext) {
    let TestReplyContext { handler, .. } = reply_context;

    let result =
        tokio::task::spawn_blocking(move || handler.system_time("pkg", SystemTimeRequest {}))
            .await
            .unwrap();

    assert_ok!(result.as_ref());
    assert!(result.unwrap().timestamp > 0);
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_analytics_requires_registered_extension(
    reply_context: TestReplyContext,
) {
    let TestReplyContext { handler, .. } = reply_context;

    let res = tokio::task::spawn_blocking(move || {
        handler.get_analytics(
            "unregistered.ext",
            extensions_proto::moosync::types::GetAnalyticsRequest::default(),
        )
    })
    .await
    .unwrap();

    assert!(matches!(
        res,
        Err(extensions::ExtensionError::NoExtensionFound)
    ));
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_notify_player_event_ignores_inactive_extension(
    reply_context: TestReplyContext,
) {
    use extensions_proto::moosync::types::{
        NotifyPlayerEventRequest, PlayerEvent, player_event::Event,
    };
    use player::PlayerHandler;

    let TestReplyContext { handler, sm, .. } = reply_context;
    let active_player = sm.plugins.get::<PlayerHandler>().get_active_player_id();
    assert_ne!(active_player.as_deref(), Some("extension:test_pkg"));

    let req = NotifyPlayerEventRequest {
        event: Some(PlayerEvent {
            event: Some(Event::Play(true)),
        }),
    };
    let res = tokio::task::spawn_blocking(move || handler.notify_player_event("test_pkg", req))
        .await
        .unwrap();

    assert!(matches!(
        res,
        Err(extensions::ExtensionError::NoExtensionFound)
    ));
}

struct StubNetworkStatus(bool);

impl NetworkStatusProvider for StubNetworkStatus {
    #[tracing::instrument(level = "debug", skip_all)]
    fn is_online(&self) -> bool { self.0 }
}

#[rstest]
#[case(true)]
#[case(false)]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_get_network_status(
    reply_context: TestReplyContext,
    #[case] expected: bool,
) {
    let TestReplyContext { sm, .. } = reply_context;
    let handler = StateReplyHandler::with_network_status(sm, Arc::new(StubNetworkStatus(expected)));

    let result = tokio::task::spawn_blocking(move || handler.get_network_status("pkg"))
        .await
        .unwrap();

    assert_ok!(result.as_ref());
    assert_eq!(result.unwrap().is_online, expected);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn install_test_extension(
    state_manager: &StateManager,
    package_name: &str,
    scopes: Vec<ScopePermission>,
) {
    let extension_handler = state_manager.get_extension_handler();
    let extension_dir = extension_handler.extensions_dir.join(package_name);
    fs::create_dir_all(&extension_dir).unwrap();
    let manifest = ExtensionManifest {
        moosync_extension: true,
        package_name: package_name.to_string(),
        display_name: package_name.to_string(),
        version: "1.0.0".to_string(),
        extension_entry: "main.wasm".to_string(),
        scopes,
        ..Default::default()
    };
    let manifest_path = extension_dir.join(MANIFEST_FILE);
    fs::write(&manifest_path, manifest.encode_to_vec()).unwrap();
    fs::write(
        extension_dir.join("main.wasm"),
        [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00],
    )
    .unwrap();
    extension_handler
        .load_extension(&manifest_path, true)
        .await
        .unwrap();
    let extension = extension_handler.get_extension(package_name).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !extension.get_extension_detail().has_started && Instant::now() < deadline {
        sleep(Duration::from_millis(10)).await;
    }
    assert!(extension.get_extension_detail().has_started);
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_player_controls_scope_and_operations(reply_context: TestReplyContext) {
    let TestReplyContext { handler, sm, .. } = reply_context;
    sm.get_extension_handler()
        .set_reply_handler(Arc::new(StateReplyHandler::new(sm.clone())));
    install_test_extension(&sm, "app.test.no_ctrl", vec![]).await;
    install_test_extension(
        &sm,
        "app.test.ctrl",
        vec![ScopePermission {
            scope: ExtensionProviderScope::PlayerControls as i32,
            justification: "Remote control".to_string(),
        }],
    )
    .await;

    let denied = tokio::task::spawn_blocking({
        let handler_clone = StateReplyHandler::new(sm.clone());
        move || handler_clone.play("app.test.no_ctrl", PlayRequest {})
    })
    .await
    .unwrap();
    assert!(matches!(denied, Err(ExtensionError::MissingScope { .. })));

    let song_a = Song {
        song: Some(InnerSong {
            id: Some("other.provider:song_a".to_string()),
            extension: Some("other.provider".to_string()),
            title: Some("Track A".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let song_b = Song {
        song: Some(InnerSong {
            id: Some("other.provider:song_b".to_string()),
            extension: Some("other.provider".to_string()),
            title: Some("Track B".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let repeat_res = tokio::task::spawn_blocking(move || {
        handler
            .set_repeat(
                "app.test.ctrl",
                SetRepeatRequest {
                    repeat_mode: RepeatMode::RepeatInfinite as i32,
                },
            )
            .unwrap();
        let repeat = handler
            .get_repeat_mode("app.test.ctrl", GetRepeatModeRequest {})
            .unwrap();
        handler
            .play_song(
                "app.test.ctrl",
                PlaySongRequest {
                    songs: vec![song_a],
                    clear_queue: true,
                },
            )
            .unwrap();
        handler
            .add_to_queue(
                "app.test.ctrl",
                AddToQueueRequest {
                    songs: vec![song_b],
                },
            )
            .unwrap();
        handler
            .move_queue_item(
                "app.test.ctrl",
                MoveQueueItemRequest {
                    from_index: 1,
                    to_index: 0,
                },
            )
            .unwrap();
        let bad_seek = handler.seek("app.test.ctrl", SeekRequest { position: -1.0 });
        let bad_vol = handler.set_volume("app.test.ctrl", SetVolumeRequest { volume: 150.0 });
        let bad_remove =
            handler.remove_from_queue("app.test.ctrl", RemoveFromQueueRequest { index: 99 });
        (repeat, bad_seek, bad_vol, bad_remove)
    })
    .await
    .unwrap();

    assert_eq!(repeat_res.0.repeat_mode, RepeatMode::RepeatInfinite as i32);
    assert!(repeat_res.1.is_err());
    assert!(repeat_res.2.is_err());
    assert!(repeat_res.3.is_err());
    let queue = sm.get_player_handler().player_data.get_queue();
    assert_len_eq_x!(&queue, 2);
    assert_eq!(
        queue[0].song.as_ref().and_then(|s| s.extension.as_deref()),
        Some("other.provider")
    );
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_library_controls_scope_and_operations(reply_context: TestReplyContext) {
    let TestReplyContext {
        _temp_dir,
        handler,
        sm,
    } = reply_context;
    let scanner = sm.get_scanner_holder();
    scanner.set_scan_dirs(vec![_temp_dir.path().to_path_buf()]);
    scanner.set_thumbnail_dir(_temp_dir.path().to_path_buf());
    scanner.set_on_song(|_, _| async {});
    scanner.set_on_playlist(|_| async {});
    sm.get_extension_handler()
        .set_reply_handler(Arc::new(StateReplyHandler::new(sm.clone())));
    install_test_extension(&sm, "app.test.no_lib", vec![]).await;
    install_test_extension(
        &sm,
        "app.test.lib",
        vec![ScopePermission {
            scope: ExtensionProviderScope::LibraryControls as i32,
            justification: "Manage library".to_string(),
        }],
    )
    .await;

    let denied = tokio::task::spawn_blocking({
        let handler_clone = StateReplyHandler::new(sm.clone());
        move || {
            handler_clone.delete_playlist(
                "app.test.no_lib",
                DeletePlaylistRequest {
                    playlist_id: "missing".to_string(),
                },
            )
        }
    })
    .await
    .unwrap();
    assert!(matches!(denied, Err(ExtensionError::MissingScope { .. })));

    let song = Song {
        song: Some(InnerSong {
            id: Some("lib_song_1".to_string()),
            title: Some("Lib Song".to_string()),
            path: Some("/music/lib_song_1.mp3".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let playlist = Playlist {
        playlist_name: "Initial".to_string(),
        ..Default::default()
    };

    let (playlist_id, scan_result) = tokio::task::spawn_blocking(move || {
        let playlist_id = handler.add_playlist("app.test.lib", playlist).unwrap();
        handler
            .add_to_playlist("app.test.lib", playlist_id.clone(), vec![song])
            .unwrap();
        handler
            .rename_playlist(
                "app.test.lib",
                RenamePlaylistRequest {
                    playlist_id: playlist_id.clone(),
                    name: "Renamed".to_string(),
                },
            )
            .unwrap();
        let after_rename = handler
            .get_playlists(
                "app.test.lib",
                Playlist {
                    playlist_id: Some(playlist_id.clone()),
                    ..Default::default()
                },
                false,
            )
            .unwrap();
        assert_eq!(after_rename[0].playlist_name, "Renamed");
        handler
            .remove_from_playlist(
                "app.test.lib",
                RemoveFromPlaylistRequest {
                    playlist_id: playlist_id.clone(),
                    song_ids: vec!["lib_song_1".to_string()],
                },
            )
            .unwrap();
        let scan_result = handler.trigger_scan("app.test.lib", TriggerScanRequest {});
        handler
            .delete_playlist(
                "app.test.lib",
                DeletePlaylistRequest {
                    playlist_id: playlist_id.clone(),
                },
            )
            .unwrap();
        let after_delete = handler
            .get_playlists(
                "app.test.lib",
                Playlist {
                    playlist_id: Some(playlist_id.clone()),
                    ..Default::default()
                },
                false,
            )
            .unwrap();
        assert_is_empty!(&after_delete);
        (playlist_id, scan_result)
    })
    .await
    .unwrap();

    assert!(!playlist_id.is_empty());
    assert_ok!(scan_result);
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_provider_and_account_scopes_and_listing(
    reply_context: TestReplyContext,
) {
    let TestReplyContext { handler, sm, .. } = reply_context;
    sm.get_extension_handler()
        .set_reply_handler(Arc::new(StateReplyHandler::new(sm.clone())));
    install_test_extension(&sm, "app.test.basic", vec![]).await;
    install_test_extension(
        &sm,
        "app.test.searcher",
        vec![ScopePermission {
            scope: ExtensionProviderScope::Search as i32,
            justification: "Search".to_string(),
        }],
    )
    .await;
    install_test_extension(
        &sm,
        "app.test.manager",
        vec![
            ScopePermission {
                scope: ExtensionProviderScope::ProviderAccess as i32,
                justification: "Providers".to_string(),
            },
            ScopePermission {
                scope: ExtensionProviderScope::AccountManagement as i32,
                justification: "Accounts".to_string(),
            },
        ],
    )
    .await;

    let account = ExtensionAccountDetail {
        id: "search_acc".to_string(),
        package_name: "app.test.searcher".to_string(),
        name: "Searcher".to_string(),
        logged_in: true,
        ..Default::default()
    };

    let (denied_providers, denied_accounts, all_providers, search_providers, accounts) =
        tokio::task::spawn_blocking(move || {
            handler.set_account("app.test.searcher", account).unwrap();
            let denied_providers =
                handler.list_providers("app.test.basic", ListProvidersRequest { scope: None });
            let denied_accounts =
                handler.list_all_accounts("app.test.basic", ListAllAccountsRequest {});
            let all_providers = handler
                .list_providers("app.test.manager", ListProvidersRequest { scope: None })
                .unwrap();
            let search_providers = handler
                .list_providers(
                    "app.test.manager",
                    ListProvidersRequest {
                        scope: Some(ExtensionProviderScope::Search as i32),
                    },
                )
                .unwrap();
            let accounts = handler
                .list_all_accounts("app.test.manager", ListAllAccountsRequest {})
                .unwrap();
            (
                denied_providers,
                denied_accounts,
                all_providers,
                search_providers,
                accounts,
            )
        })
        .await
        .unwrap();

    assert!(matches!(
        denied_providers,
        Err(ExtensionError::MissingScope { .. })
    ));
    assert!(matches!(
        denied_accounts,
        Err(ExtensionError::MissingScope { .. })
    ));
    assert_len_eq_x!(&all_providers.providers, 3);
    assert_len_eq_x!(&search_providers.providers, 1);
    assert_eq!(search_providers.providers[0].key, "app.test.searcher");
    assert_len_eq_x!(&accounts.accounts, 1);
    assert_eq!(accounts.accounts[0].id, "search_acc");
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_settings_controls_validation_and_extension_prefs(
    reply_context: TestReplyContext,
) {
    let TestReplyContext { handler, sm, .. } = reply_context;
    sm.get_extension_handler()
        .set_reply_handler(Arc::new(StateReplyHandler::new(sm.clone())));
    install_test_extension(&sm, "app.test.no_settings", vec![]).await;
    install_test_extension(
        &sm,
        "app.test.settings",
        vec![ScopePermission {
            scope: ExtensionProviderScope::SettingsControls as i32,
            justification: "Manage settings".to_string(),
        }],
    )
    .await;

    let internal_key = ALL_PREFERENCES
        .iter()
        .find(|specification| specification.internal)
        .map(|specification| specification.item.id.clone())
        .expect("at least one internal preference exists");
    let extension_key = "ext:app.test.settings:enabled".to_string();
    let log_level_key = LOG_LEVEL.id.clone();

    let result = tokio::task::spawn_blocking(move || {
        handler
            .register_user_preference(
                "app.test.settings",
                vec![PreferenceItem {
                    id: "enabled".to_string(),
                    title: "Enabled".to_string(),
                    pref_type: PreferenceType::ToggleGroup as i32,
                    ..Default::default()
                }],
            )
            .unwrap();
        let denied = handler.list_settings("app.test.no_settings", ListSettingsRequest {});
        let listed = handler
            .list_settings("app.test.settings", ListSettingsRequest {})
            .unwrap();
        let internal_rejected =
            handler.get_setting("app.test.settings", GetSettingRequest { key: internal_key });
        let unknown_rejected = handler.get_setting(
            "app.test.settings",
            GetSettingRequest {
                key: "unknown.secret.key".to_string(),
            },
        );
        let before_save = handler
            .get_setting(
                "app.test.settings",
                GetSettingRequest {
                    key: extension_key.clone(),
                },
            )
            .unwrap();
        let bad_ext_type = handler.set_setting(
            "app.test.settings",
            SetSettingRequest {
                key: extension_key.clone(),
                value: Some(PreferenceValue {
                    value: Some(PreferenceRawValue::StringValue("not-a-bool".to_string())),
                }),
            },
        );
        handler
            .set_setting(
                "app.test.settings",
                SetSettingRequest {
                    key: extension_key.clone(),
                    value: Some(PreferenceValue {
                        value: Some(PreferenceRawValue::BoolValue(true)),
                    }),
                },
            )
            .unwrap();
        let after_save = handler
            .get_setting(
                "app.test.settings",
                GetSettingRequest {
                    key: extension_key.clone(),
                },
            )
            .unwrap();
        let bad_option = handler.set_setting(
            "app.test.settings",
            SetSettingRequest {
                key: log_level_key.clone(),
                value: Some(PreferenceValue {
                    value: Some(PreferenceRawValue::StringValue("invalid_level".to_string())),
                }),
            },
        );
        handler
            .set_setting(
                "app.test.settings",
                SetSettingRequest {
                    key: log_level_key.clone(),
                    value: Some(PreferenceValue {
                        value: Some(PreferenceRawValue::StringValue("debug".to_string())),
                    }),
                },
            )
            .unwrap();
        handler
            .reset_setting(
                "app.test.settings",
                ResetSettingRequest { key: log_level_key },
            )
            .unwrap();
        (
            denied,
            listed,
            internal_rejected,
            unknown_rejected,
            before_save,
            bad_ext_type,
            after_save,
            bad_option,
        )
    })
    .await
    .unwrap();

    assert!(matches!(result.0, Err(ExtensionError::MissingScope { .. })));
    assert!(
        result
            .1
            .settings
            .iter()
            .any(|item| item.id == "ext:app.test.settings:enabled")
    );
    assert!(result.2.is_err());
    assert!(result.3.is_err());
    assert_eq!(
        result.4.setting.as_ref().map(|item| item.pref_type),
        Some(PreferenceType::ToggleGroup as i32)
    );
    assert!(result.5.is_err());
    assert_eq!(
        result
            .6
            .setting
            .as_ref()
            .and_then(|item| item.value.as_ref())
            .and_then(|value| value.value.as_ref()),
        Some(&PreferenceRawValue::BoolValue(true))
    );
    assert!(result.7.is_err());
}

#[rstest]
#[tokio::test(flavor = "multi_thread")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reply_handler_preload_songs_requires_player_controls_scope(
    reply_context: TestReplyContext,
) {
    let TestReplyContext {
        _temp_dir,
        sm,
        handler,
    } = reply_context;
    let ext_root = _temp_dir.path().join("extensions");
    register_manifest_extension(
        &sm,
        &ext_root,
        "app.test.no_preload",
        &[ExtensionProviderScope::PlaylistContextMenu],
    )
    .await;
    register_manifest_extension(
        &sm,
        &ext_root,
        "app.test.with_preload",
        &[ExtensionProviderScope::PlayerControls],
    )
    .await;
    let song = Song {
        song: Some(InnerSong {
            id: Some("remote_1".to_string()),
            title: Some("Remote Track".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let (denied, allowed) = tokio::task::spawn_blocking(move || {
        let denied = handler.preload_songs(
            "app.test.no_preload",
            PreloadSongsRequest {
                songs: vec![song.clone()],
            },
        );
        let allowed = handler.preload_songs(
            "app.test.with_preload",
            PreloadSongsRequest { songs: vec![song] },
        );
        (denied, allowed)
    })
    .await
    .unwrap();

    assert!(matches!(denied, Err(ExtensionError::MissingScope { .. })));
    assert_ok!(allowed);
}
