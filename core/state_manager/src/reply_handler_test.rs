use std::{sync::Arc, time::Duration};

use assertables::{assert_is_empty, assert_len_eq_x, assert_none, assert_ok, assert_some_eq_x};
use extensions::{RegistryKeyStorage, ReplyHandler};
use extensions_proto::moosync::types::{PlayerState, SystemTimeRequest};
use rstest::{fixture, rstest};
use songs_proto::moosync::types::{
    Album, GetSongOptions, InnerSong, Playlist, SearchableSong, Song,
};
use tempdir::TempDir;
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
