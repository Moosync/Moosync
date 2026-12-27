use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use assertables::assert_ok;
use database::Database;
use file_scanner::{PlaylistSongId, ScannerHolder};
use preferences::{
    keys::{
        ARTIST_SPLITTER, DEFAULT_ARTIST_SPLITTER, DEFAULT_MIN_SONG_DURATION_SECS,
        EXCLUDE_MUSIC_PATHS, MIN_SONG_DURATION, MUSIC_PATHS, SCAN_THREADS,
    },
    preferences::PreferenceConfig,
};
use preferences_proto::moosync::types::{
    PreferenceItem, PreferenceValue, StringList, preference_value,
};
use rstest::{fixture, rstest};
use songs_proto::moosync::types::{
    GetSongOptions, InnerSong, PlaybackUrl, Playlist, SearchableSong, Song, SongType,
};
use tempdir::TempDir;
use tracing_test::traced_test;
use types::plugin::PluginContext;

use crate::{
    StateManager,
    hooks::{Hook, scanner::ScannerHook},
};

struct TestSmContext {
    pub _temp_dir: TempDir,
    pub sm: StateManager,
}

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
fn sm_context() -> TestSmContext {
    let temp_dir = TempDir::new("moosync_sm_scanner_hook_test").expect("failed to create temp dir");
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
async fn test_scanner_hook_on_startup(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let hook = ScannerHook::new();

    assert_ok!(hook.on_startup(&sm).await);

    let pref = sm.get_preference_config();
    pref.save(PreferenceItem {
        id: SCAN_THREADS.id.clone(),
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::NumberValue(4.0)),
        }),
        ..SCAN_THREADS.clone()
    })
    .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let scanner = sm.get_scanner_holder();
    assert_eq!(scanner.get_scan_threads(), Some(4));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_save_scanned_songs_without_playlist(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let db = sm.plugins.get::<Database>();
    let test_song = Song {
        song: Some(InnerSong {
            id: Some("scanner_song_1".to_string()),
            title: Some("Song 1".to_string()),
            path: Some("/music/song1.mp3".to_string()),
            r#type: SongType::Local.into(),
            ..Default::default()
        }),
        ..Default::default()
    };

    super::save_scanned_songs(db.clone(), None, vec![test_song]).await;

    let songs = db
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong {
                title: Some("Song 1".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .expect("failed to get songs");
    assert_eq!(songs.len(), 1);
    assert_eq!(
        songs[0].song.as_ref().unwrap().title.as_deref(),
        Some("Song 1")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_save_scanned_songs_with_playlist(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let db = sm.plugins.get::<Database>();
    let playlist_id = db
        .create_playlist(Playlist {
            playlist_name: "Test Playlist".to_string(),
            ..Default::default()
        })
        .await
        .expect("failed to create playlist");

    let test_song = Song {
        song: Some(InnerSong {
            id: Some("scanner_song_2".to_string()),
            title: Some("Song 2".to_string()),
            path: Some("/music/song2.mp3".to_string()),
            r#type: SongType::Local.into(),
            ..Default::default()
        }),
        ..Default::default()
    };

    super::save_scanned_songs(db.clone(), Some(playlist_id.clone()), vec![test_song]).await;

    let songs = db
        .get_songs_by_options(GetSongOptions {
            playlist: Some(Playlist {
                playlist_id: Some(playlist_id),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .expect("failed to get playlist songs");
    assert_eq!(songs.len(), 1);
    assert_eq!(
        songs[0].song.as_ref().unwrap().title.as_deref(),
        Some("Song 2")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_or_create_playlist_song_path_new(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let db = sm.plugins.get::<Database>();
    let path = PathBuf::from("/music/resolved_song.flac");

    let resolved =
        super::resolve_or_create_playlist_song(&db, PlaylistSongId::Path(path.clone())).await;

    assert!(resolved.is_some());
    let song = resolved.unwrap();
    let inner = song.song.expect("inner song is missing");
    assert_eq!(inner.path.as_deref(), Some("/music/resolved_song.flac"));
    assert_eq!(inner.title.as_deref(), Some("resolved_song"));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_or_create_playlist_song_url_new(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let db = sm.plugins.get::<Database>();
    let url = "https://example.com/stream.mp3".to_string();

    let resolved =
        super::resolve_or_create_playlist_song(&db, PlaylistSongId::Url(url.clone())).await;

    assert!(resolved.is_some());
    let song = resolved.unwrap();
    let inner = song.song.expect("inner song is missing");
    assert_eq!(
        inner.playback_url.as_ref().map(|p| p.url.as_str()),
        Some("https://example.com/stream.mp3")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_or_create_playlist_song_existing(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let db = sm.plugins.get::<Database>();
    let existing_song = Song {
        song: Some(InnerSong {
            id: Some("existing_1".to_string()),
            title: Some("Existing Song".to_string()),
            path: Some("/music/existing.mp3".to_string()),
            r#type: SongType::Local.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    db.insert_songs(vec![existing_song])
        .await
        .expect("insert failed");

    let resolved = super::resolve_or_create_playlist_song(
        &db,
        PlaylistSongId::Path(PathBuf::from("/music/existing.mp3")),
    )
    .await;

    assert!(resolved.is_some());
    let song = resolved.unwrap();
    assert_eq!(
        song.song.as_ref().unwrap().id.as_deref(),
        Some("existing_1")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_save_scanned_playlists(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let db = sm.plugins.get::<Database>();
    let playlist = Playlist {
        playlist_name: "Imported Playlist".to_string(),
        ..Default::default()
    };
    let identifiers = vec![
        PlaylistSongId::Path(PathBuf::from("/music/song_a.mp3")),
        PlaylistSongId::Url("https://moosync.app/stream.ogg".to_string()),
    ];

    super::save_scanned_playlists(db.clone(), vec![(playlist, identifiers)]).await;

    let playlists = db
        .get_playlists(Playlist::default(), false)
        .await
        .expect("failed to get playlists");
    assert_eq!(playlists.len(), 1);
    assert_eq!(playlists[0].playlist_name, "Imported Playlist");

    let playlist_id = playlists[0].playlist_id.as_ref().unwrap();
    let songs = db
        .get_songs_by_options(GetSongOptions {
            playlist: Some(Playlist {
                playlist_id: Some(playlist_id.clone()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .expect("failed to get playlist songs");
    assert_eq!(songs.len(), 2);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_update_periodic_scan(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let scanner = sm.plugins.get::<ScannerHolder>();
    let mut task_handle = None;

    super::update_periodic_scan(0, scanner.clone(), &mut task_handle);
    assert!(task_handle.is_none());

    super::update_periodic_scan(10, scanner.clone(), &mut task_handle);
    assert!(task_handle.is_some());

    super::update_periodic_scan(0, scanner.clone(), &mut task_handle);
    assert!(task_handle.is_none());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_sync_music_paths(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let scanner = sm.plugins.get::<ScannerHolder>();
    let preferences = sm.plugins.get::<PreferenceConfig>();
    let database = sm.plugins.get::<Database>();

    super::sync_music_paths(
        "other_key".to_string(),
        scanner.clone(),
        preferences.clone(),
        database.clone(),
    )
    .await;

    super::sync_music_paths(
        MUSIC_PATHS.id.clone(),
        scanner.clone(),
        preferences.clone(),
        database.clone(),
    )
    .await;

    assert!(!scanner.get_scan_dirs().is_empty());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_load_artist_splitter_default_and_empty(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let pref = sm.get_preference_config();

    assert_eq!(super::load_artist_splitter(&pref), DEFAULT_ARTIST_SPLITTER);

    pref.save(PreferenceItem {
        id: ARTIST_SPLITTER.id.clone(),
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::StringValue(String::new())),
        }),
        ..ARTIST_SPLITTER.clone()
    })
    .unwrap();
    assert_eq!(super::load_artist_splitter(&pref), "");

    pref.save(PreferenceItem {
        id: ARTIST_SPLITTER.id.clone(),
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::StringValue(";".to_string())),
        }),
        ..ARTIST_SPLITTER.clone()
    })
    .unwrap();
    assert_eq!(super::load_artist_splitter(&pref), ";");
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_artist_splitter_change_updates_scanner_and_rescans(sm_context: TestSmContext) {
    let TestSmContext {
        _temp_dir: temp_dir,
        sm,
    } = sm_context;
    let music_dir = temp_dir.path().join("music");
    std::fs::create_dir_all(&music_dir).unwrap();

    let pref = sm.get_preference_config();
    pref.save(PreferenceItem {
        id: MUSIC_PATHS.id.clone(),
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::ListValue(
                preferences_proto::moosync::types::StringList {
                    values: vec![music_dir.to_string_lossy().to_string()],
                },
            )),
        }),
        ..MUSIC_PATHS.clone()
    })
    .unwrap();

    let hook = ScannerHook::new();
    assert_ok!(hook.on_startup(&sm).await);
    tokio::time::sleep(Duration::from_millis(50)).await;

    let scanner = sm.get_scanner_holder();
    assert_eq!(
        scanner.get_artist_split().as_deref(),
        Some(DEFAULT_ARTIST_SPLITTER)
    );

    let mut rx = scanner.add_subscriber();

    pref.save(PreferenceItem {
        id: ARTIST_SPLITTER.id.clone(),
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::StringValue(";".to_string())),
        }),
        ..ARTIST_SPLITTER.clone()
    })
    .unwrap();

    let mut saw_stopped = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
            Ok(Some(file_scanner::ScanProgress::STOPPED)) => {
                saw_stopped = true;
                break;
            }
            Ok(Some(_)) => {}
            _ => break,
        }
    }

    assert_eq!(scanner.get_artist_split().as_deref(), Some(";"));
    assert!(saw_stopped, "expected rescan to run and emit STOPPED");
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_load_min_song_duration_default_custom_zero_and_negative(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let pref = sm.get_preference_config();

    assert_eq!(
        super::load_min_song_duration(&pref),
        DEFAULT_MIN_SONG_DURATION_SECS as i64
    );

    pref.save(PreferenceItem {
        id: MIN_SONG_DURATION.id.clone(),
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::NumberValue(15.0)),
        }),
        ..MIN_SONG_DURATION.clone()
    })
    .unwrap();
    assert_eq!(super::load_min_song_duration(&pref), 15);

    pref.save(PreferenceItem {
        id: MIN_SONG_DURATION.id.clone(),
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::NumberValue(0.0)),
        }),
        ..MIN_SONG_DURATION.clone()
    })
    .unwrap();
    assert_eq!(super::load_min_song_duration(&pref), 0);

    pref.save(PreferenceItem {
        id: MIN_SONG_DURATION.id.clone(),
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::NumberValue(-10.0)),
        }),
        ..MIN_SONG_DURATION.clone()
    })
    .unwrap();
    assert_eq!(super::load_min_song_duration(&pref), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_min_song_duration_change_updates_scanner_and_rescans(sm_context: TestSmContext) {
    let TestSmContext {
        _temp_dir: temp_dir,
        sm,
    } = sm_context;
    let music_dir = temp_dir.path().join("music");
    std::fs::create_dir_all(&music_dir).unwrap();
    let pref = sm.get_preference_config();
    pref.save(PreferenceItem {
        id: MUSIC_PATHS.id.clone(),
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::ListValue(
                preferences_proto::moosync::types::StringList {
                    values: vec![music_dir.to_string_lossy().to_string()],
                },
            )),
        }),
        ..MUSIC_PATHS.clone()
    })
    .unwrap();
    let hook = ScannerHook::new();
    assert_ok!(hook.on_startup(&sm).await);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let scanner = sm.get_scanner_holder();
    assert_eq!(scanner.get_min_song_duration(), 30);
    let mut rx = scanner.add_subscriber();

    pref.save(PreferenceItem {
        id: MIN_SONG_DURATION.id.clone(),
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::NumberValue(10.0)),
        }),
        ..MIN_SONG_DURATION.clone()
    })
    .unwrap();

    let mut saw_stopped = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
            Ok(Some(file_scanner::ScanProgress::STOPPED)) => {
                saw_stopped = true;
                break;
            }
            Ok(Some(_)) => {}
            _ => break,
        }
    }
    assert_eq!(scanner.get_min_song_duration(), 10);
    assert!(saw_stopped);
}

#[tracing::instrument(level = "debug", skip_all)]
fn write_minimal_wav(path: &Path) {
    let data_len: u32 = 160;
    let riff_size: u32 = 36 + data_len;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&riff_size.to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&8000u32.to_le_bytes());
    bytes.extend_from_slice(&16000u32.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    bytes.resize(44 + data_len as usize, 0u8);
    fs::write(path, bytes).unwrap();
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_destructive_scan_removes_deleted_local_songs_and_preserves_remote_songs(
    sm_context: TestSmContext,
) {
    let TestSmContext {
        _temp_dir: temp_dir,
        sm: state_manager,
    } = sm_context;
    let music_dir = temp_dir.path().join("music");
    fs::create_dir_all(&music_dir).unwrap();
    let song1_path = music_dir.join("song1.wav");
    let song2_path = music_dir.join("song2.wav");
    write_minimal_wav(&song1_path);
    write_minimal_wav(&song2_path);
    let song1_canonical = fs::canonicalize(&song1_path)
        .unwrap()
        .to_string_lossy()
        .to_string();
    let song2_canonical = fs::canonicalize(&song2_path)
        .unwrap()
        .to_string_lossy()
        .to_string();
    let database = state_manager.get_database();
    let remote_song = Song {
        song: Some(InnerSong {
            id: Some("remote_1".to_string()),
            title: Some("Remote Stream".to_string()),
            path: None,
            playback_url: Some(PlaybackUrl {
                url: "https://example.com/live.ogg".to_string(),
                ..Default::default()
            }),
            r#type: SongType::Url.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    database.insert_songs(vec![remote_song]).await.unwrap();
    let preferences = state_manager.get_preference_config();
    preferences
        .save(PreferenceItem {
            id: MUSIC_PATHS.id.clone(),
            value: Some(PreferenceValue {
                value: Some(preference_value::Value::ListValue(StringList {
                    values: vec![music_dir.to_string_lossy().to_string()],
                })),
            }),
            ..MUSIC_PATHS.clone()
        })
        .unwrap();
    preferences
        .save(PreferenceItem {
            id: MIN_SONG_DURATION.id.clone(),
            value: Some(PreferenceValue {
                value: Some(preference_value::Value::NumberValue(0.0)),
            }),
            ..MIN_SONG_DURATION.clone()
        })
        .unwrap();
    let hook = ScannerHook::new();
    assert_ok!(hook.on_startup(&state_manager).await);
    let scanner = state_manager.get_scanner_holder();
    let query = GetSongOptions {
        song: Some(SearchableSong::default()),
        ..Default::default()
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let count = database
            .get_songs_by_options(query.clone())
            .await
            .unwrap()
            .len();
        if count == 3 && !scanner.is_scanning() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for initial scan, got {count} songs"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    fs::remove_file(&song2_path).unwrap();
    let res = scanner.start_scan().await;

    assert_ok!(res);
    let remaining = database.get_songs_by_options(query).await.unwrap();
    let ids: Vec<Option<String>> = remaining
        .iter()
        .map(|s| s.song.as_ref().and_then(|inner| inner.id.clone()))
        .collect();
    let paths: Vec<Option<String>> = remaining
        .iter()
        .map(|s| s.song.as_ref().and_then(|inner| inner.path.clone()))
        .collect();
    assert_eq!(remaining.len(), 2);
    assert!(ids.contains(&Some("remote_1".to_string())));
    assert!(paths.contains(&Some(song1_canonical)));
    assert!(!paths.contains(&Some(song2_canonical)));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_destructive_scan_removes_all_local_songs_when_all_deleted(sm_context: TestSmContext) {
    let TestSmContext {
        _temp_dir: temp_dir,
        sm: state_manager,
    } = sm_context;
    let music_dir = temp_dir.path().join("music");
    fs::create_dir_all(&music_dir).unwrap();
    let song1_path = music_dir.join("song1.wav");
    let song2_path = music_dir.join("song2.wav");
    write_minimal_wav(&song1_path);
    write_minimal_wav(&song2_path);
    let database = state_manager.get_database();
    let remote_song = Song {
        song: Some(InnerSong {
            id: Some("remote_1".to_string()),
            title: Some("Remote Stream".to_string()),
            path: None,
            playback_url: Some(PlaybackUrl {
                url: "https://example.com/live.ogg".to_string(),
                ..Default::default()
            }),
            r#type: SongType::Url.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    database.insert_songs(vec![remote_song]).await.unwrap();
    let preferences = state_manager.get_preference_config();
    preferences
        .save(PreferenceItem {
            id: MUSIC_PATHS.id.clone(),
            value: Some(PreferenceValue {
                value: Some(preference_value::Value::ListValue(StringList {
                    values: vec![music_dir.to_string_lossy().to_string()],
                })),
            }),
            ..MUSIC_PATHS.clone()
        })
        .unwrap();
    preferences
        .save(PreferenceItem {
            id: MIN_SONG_DURATION.id.clone(),
            value: Some(PreferenceValue {
                value: Some(preference_value::Value::NumberValue(0.0)),
            }),
            ..MIN_SONG_DURATION.clone()
        })
        .unwrap();
    let hook = ScannerHook::new();
    assert_ok!(hook.on_startup(&state_manager).await);
    let scanner = state_manager.get_scanner_holder();
    let query = GetSongOptions {
        song: Some(SearchableSong::default()),
        ..Default::default()
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let count = database
            .get_songs_by_options(query.clone())
            .await
            .unwrap()
            .len();
        if count == 3 && !scanner.is_scanning() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for initial scan, got {count} songs"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    fs::remove_file(&song1_path).unwrap();
    fs::remove_file(&song2_path).unwrap();
    let res = scanner.start_scan().await;

    assert_ok!(res);
    let remaining = database.get_songs_by_options(query).await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(
        remaining[0]
            .song
            .as_ref()
            .and_then(|inner| inner.id.as_deref()),
        Some("remote_1")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_remove_missing_scanned_songs(sm_context: TestSmContext) {
    let TestSmContext {
        sm: state_manager, ..
    } = sm_context;
    let database = state_manager.plugins.get::<Database>();
    let kept = Song {
        song: Some(InnerSong {
            id: Some("keep_1".to_string()),
            title: Some("Keep".to_string()),
            path: Some("/music/keep.wav".to_string()),
            r#type: SongType::Local.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let missing = Song {
        song: Some(InnerSong {
            id: Some("miss_1".to_string()),
            title: Some("Missing".to_string()),
            path: Some("/music/missing.wav".to_string()),
            r#type: SongType::Local.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    database.insert_songs(vec![kept, missing]).await.unwrap();
    let scanned_paths = HashSet::from(["/music/keep.wav".to_string()]);

    super::remove_missing_scanned_songs(database.clone(), scanned_paths).await;

    let remaining = database
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong::default()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(
        remaining[0]
            .song
            .as_ref()
            .and_then(|inner| inner.id.as_deref()),
        Some("keep_1")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_exclude_music_paths_change_removes_excluded_songs(sm_context: TestSmContext) {
    let TestSmContext {
        _temp_dir: temp_dir,
        sm: state_manager,
    } = sm_context;
    let music_dir = temp_dir.path().join("music");
    let excluded_dir = music_dir.join("excluded");
    fs::create_dir_all(&excluded_dir).unwrap();
    let keep_path = music_dir.join("keep.wav");
    let excluded_path = excluded_dir.join("drop.wav");
    write_minimal_wav(&keep_path);
    write_minimal_wav(&excluded_path);
    let keep_canonical = fs::canonicalize(&keep_path)
        .unwrap()
        .to_string_lossy()
        .to_string();
    let excluded_canonical = fs::canonicalize(&excluded_path)
        .unwrap()
        .to_string_lossy()
        .to_string();
    let preferences = state_manager.get_preference_config();
    preferences
        .save(PreferenceItem {
            id: MUSIC_PATHS.id.clone(),
            value: Some(PreferenceValue {
                value: Some(preference_value::Value::ListValue(StringList {
                    values: vec![music_dir.to_string_lossy().to_string()],
                })),
            }),
            ..MUSIC_PATHS.clone()
        })
        .unwrap();
    preferences
        .save(PreferenceItem {
            id: MIN_SONG_DURATION.id.clone(),
            value: Some(PreferenceValue {
                value: Some(preference_value::Value::NumberValue(0.0)),
            }),
            ..MIN_SONG_DURATION.clone()
        })
        .unwrap();
    let hook = ScannerHook::new();
    assert_ok!(hook.on_startup(&state_manager).await);
    let database = state_manager.get_database();
    let scanner = state_manager.get_scanner_holder();
    let query = GetSongOptions {
        song: Some(SearchableSong::default()),
        ..Default::default()
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let count = database
            .get_songs_by_options(query.clone())
            .await
            .unwrap()
            .len();
        if count == 2 && !scanner.is_scanning() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    preferences
        .save(PreferenceItem {
            id: EXCLUDE_MUSIC_PATHS.id.clone(),
            value: Some(PreferenceValue {
                value: Some(preference_value::Value::ListValue(StringList {
                    values: vec![excluded_dir.to_string_lossy().to_string()],
                })),
            }),
            ..EXCLUDE_MUSIC_PATHS.clone()
        })
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut remaining = Vec::new();
    while tokio::time::Instant::now() < deadline {
        remaining = database.get_songs_by_options(query.clone()).await.unwrap();
        if remaining.len() == 1 && !scanner.is_scanning() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let paths: Vec<Option<String>> = remaining
        .iter()
        .map(|s| s.song.as_ref().and_then(|inner| inner.path.clone()))
        .collect();
    assert_eq!(remaining.len(), 1);
    assert!(paths.contains(&Some(keep_canonical)));
    assert!(!paths.contains(&Some(excluded_canonical)));
}
