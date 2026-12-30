use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use extensions::{Extension, ExtensionError, ExtensionHandler, ReplyHandler};
use extensions_proto::{
    moosync::types::{
        ContextMenuActionRequest, ExtensionAccountDetail, GetListeningHistoryRequest,
        GetListeningHistoryResponse, GetNetworkStatusResponse, PreferenceArgs,
        PreferenceChangedRequest, RequestedPlaylistSongsRequest, RequestedPlaylistsRequest,
        RequestedRecommendationsRequest, RequestedSongContextMenuRequest, SystemTimeRequest,
        SystemTimeResponse,
    },
    struct_proto::google::protobuf::{Struct, Value as ProtoValue, value::Kind as ProtoValueKind},
};
use preferences_proto::moosync::types::PreferenceItem;
use songs_proto::moosync::types::{
    Album, Artist, Genre, GetSongOptions, InnerSong, ListeningHistoryEntry, Playlist, Song,
    SongType,
};
use tempdir::TempDir;

const PACKAGE_NAME: &str = "app.moosync.taste_explorer";
const SAMPLE_NOW_SECS: i64 = 1_704_535_200;

fn make_song(id: &str, title: &str, artist: &str, genre: &str) -> Song {
    Song {
        song: Some(InnerSong {
            id: Some(id.to_string()),
            title: Some(title.to_string()),
            path: Some(format!("/music/{id}.mp3")),
            r#type: SongType::Local as i32,
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some(artist.to_string()),
            ..Default::default()
        }],
        album: Some(Album {
            album_name: Some("Test Album".to_string()),
            ..Default::default()
        }),
        genre: vec![Genre {
            genre_name: Some(genre.to_string()),
            ..Default::default()
        }],
    }
}

struct MockHostReplyHandler {
    songs: Vec<Song>,
    history: Vec<ListeningHistoryEntry>,
    preferences: Mutex<HashMap<String, ProtoValue>>,
    registered_prefs: Mutex<Vec<PreferenceItem>>,
    created_playlists: Mutex<Vec<Playlist>>,
    added_to_playlists: Mutex<Vec<(String, Vec<Song>)>>,
}

impl MockHostReplyHandler {
    fn new() -> Self {
        let en_upbeat = make_song("en_1", "Sunrise Drive", "Pulse DJ", "edm");
        let hi_lowkey = make_song("hi_1", "तुम ही हो", "Arijit Singh", "bollywood");
        let ja_lofi = make_song("ja_1", "夜に駆ける", "Chill Tokyo", "lo-fi");
        let en_focus = make_song("en_2", "Quiet Piano", "Studio Keys", "classical");
        let hi_party = make_song("hi_2", "Dance Beat", "Desi Groove", "dance");

        let history = vec![
            ListeningHistoryEntry {
                id: 1,
                song_id: "en_1".to_string(),
                started_at: SAMPLE_NOW_SECS - 3_600,
                listened_seconds: 200.0,
                song_duration: Some(205.0),
                completed: true,
                skipped: false,
                replayed: false,
                song: Some(en_upbeat.clone()),
                ..Default::default()
            },
            ListeningHistoryEntry {
                id: 2,
                song_id: "hi_1".to_string(),
                started_at: SAMPLE_NOW_SECS - 43_200,
                listened_seconds: 220.0,
                song_duration: Some(230.0),
                completed: true,
                skipped: false,
                replayed: false,
                song: Some(hi_lowkey.clone()),
                ..Default::default()
            },
            ListeningHistoryEntry {
                id: 3,
                song_id: "ja_1".to_string(),
                started_at: SAMPLE_NOW_SECS - 50_000,
                listened_seconds: 190.0,
                song_duration: Some(200.0),
                completed: true,
                skipped: false,
                replayed: false,
                song: Some(ja_lofi.clone()),
                ..Default::default()
            },
        ];

        Self {
            songs: vec![en_upbeat, hi_lowkey, ja_lofi, en_focus, hi_party],
            history,
            preferences: Mutex::new(HashMap::new()),
            registered_prefs: Mutex::new(Vec::new()),
            created_playlists: Mutex::new(Vec::new()),
            added_to_playlists: Mutex::new(Vec::new()),
        }
    }

    fn set_bool_pref(&self, key: &str, value: bool) {
        self.preferences.lock().unwrap().insert(
            key.to_string(),
            ProtoValue {
                kind: Some(ProtoValueKind::BoolValue(value)),
            },
        );
    }

    fn registered_pref_ids(&self) -> Vec<String> {
        self.registered_prefs
            .lock()
            .unwrap()
            .iter()
            .map(|item| item.id.clone())
            .collect()
    }
}

impl ReplyHandler for MockHostReplyHandler {
    fn get_song(&self, _: &str, _: GetSongOptions) -> Result<Vec<Song>, ExtensionError> {
        Ok(self.songs.clone())
    }

    fn get_albums(&self, _: &str, _: Album, _: bool) -> Result<Vec<Album>, ExtensionError> {
        Ok(Vec::new())
    }

    fn get_artists(&self, _: &str, _: Artist, _: bool) -> Result<Vec<Artist>, ExtensionError> {
        Ok(Vec::new())
    }

    fn get_genres(&self, _: &str, _: Genre, _: bool) -> Result<Vec<Genre>, ExtensionError> {
        Ok(Vec::new())
    }

    fn get_playlists(
        &self,
        _: &str,
        _: Playlist,
        _: bool,
    ) -> Result<Vec<Playlist>, ExtensionError> {
        Ok(Vec::new())
    }

    fn get_current_song(&self, _: &str) -> Result<Option<Song>, ExtensionError> { Ok(None) }
    fn get_player_state(&self, _: &str) -> Result<i32, ExtensionError> { Ok(0) }
    fn get_volume(&self, _: &str) -> Result<f64, ExtensionError> { Ok(1.0) }
    fn get_time(&self, _: &str) -> Result<f64, ExtensionError> { Ok(0.0) }
    fn get_queue(&self, _: &str) -> Result<(Vec<Song>, usize), ExtensionError> {
        Ok((Vec::new(), 0))
    }

    fn get_preference(&self, _: &str, key: &str) -> Result<Option<ProtoValue>, ExtensionError> {
        Ok(self.preferences.lock().unwrap().get(key).cloned())
    }

    fn set_preference(
        &self,
        _: &str,
        key: &str,
        value: ProtoValue,
    ) -> Result<bool, ExtensionError> {
        self.preferences
            .lock()
            .unwrap()
            .insert(key.to_string(), value);
        Ok(true)
    }

    fn get_secure(&self, _: &str, _: &str) -> Result<Option<ProtoValue>, ExtensionError> {
        Ok(None)
    }

    fn set_secure(&self, _: &str, _: &str, _: ProtoValue) -> Result<bool, ExtensionError> {
        Ok(true)
    }

    fn add_songs(&self, _: &str, songs: Vec<Song>) -> Result<Vec<Song>, ExtensionError> {
        Ok(songs)
    }

    fn remove_song(&self, _: &str, _: Song) -> Result<bool, ExtensionError> { Ok(true) }
    fn update_song(&self, _: &str, song: Song) -> Result<Song, ExtensionError> { Ok(song) }

    fn add_playlist(&self, _: &str, playlist: Playlist) -> Result<String, ExtensionError> {
        let mut playlists = self.created_playlists.lock().unwrap();
        let id = format!("created_pl_{}", playlists.len() + 1);
        playlists.push(playlist);
        Ok(id)
    }

    fn add_to_playlist(
        &self,
        _: &str,
        playlist_id: String,
        songs: Vec<Song>,
    ) -> Result<bool, ExtensionError> {
        self.added_to_playlists
            .lock()
            .unwrap()
            .push((playlist_id, songs));
        Ok(true)
    }

    fn register_oauth(&self, _: &str, _: String) -> Result<bool, ExtensionError> { Ok(true) }
    fn open_external_url(&self, _: &str, _: String) -> Result<bool, ExtensionError> { Ok(true) }
    fn set_account(&self, _: &str, _: ExtensionAccountDetail) -> Result<bool, ExtensionError> {
        Ok(true)
    }

    fn register_user_preference(
        &self,
        _: &str,
        prefs: Vec<PreferenceItem>,
    ) -> Result<bool, ExtensionError> {
        self.registered_prefs.lock().unwrap().extend(prefs);
        Ok(true)
    }

    fn unregister_user_preference(&self, _: &str, _: Vec<String>) -> Result<bool, ExtensionError> {
        Ok(true)
    }

    fn extensions_updated(&self, _: &str) -> Result<(), ExtensionError> { Ok(()) }
    fn get_app_version(&self, _: &str) -> Result<String, ExtensionError> {
        Ok("11.0.2".to_string())
    }
    fn get_cache(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, ExtensionError> { Ok(None) }
    fn set_cache(
        &self,
        _: &str,
        _: &str,
        _: Vec<u8>,
        _: Option<u64>,
    ) -> Result<bool, ExtensionError> {
        Ok(true)
    }

    fn system_time(
        &self,
        _: &str,
        _: SystemTimeRequest,
    ) -> Result<SystemTimeResponse, ExtensionError> {
        Ok(SystemTimeResponse {
            timestamp: SAMPLE_NOW_SECS as u64,
        })
    }

    fn get_listening_history(
        &self,
        _: &str,
        _: GetListeningHistoryRequest,
    ) -> Result<GetListeningHistoryResponse, ExtensionError> {
        Ok(GetListeningHistoryResponse {
            entries: self.history.clone(),
            next_page_token: None,
            total_count: self.history.len() as u64,
        })
    }

    fn get_network_status(&self, _: &str) -> Result<GetNetworkStatusResponse, ExtensionError> {
        Ok(GetNetworkStatusResponse { is_online: false })
    }
}

fn find_extension_source_dir() -> PathBuf {
    let runfiles_dir = std::env::var("TEST_SRCDIR").unwrap_or_else(|_| ".".to_string());
    let candidates = [
        PathBuf::from(&runfiles_dir).join("_main/extensions/taste_explorer"),
        PathBuf::from(&runfiles_dir).join("moosync/extensions/taste_explorer"),
    ];
    for candidate in candidates {
        if candidate.exists() {
            return candidate;
        }
    }
    panic!("Could not locate taste_explorer extension runfiles in {runfiles_dir}");
}

fn copy_unpacked_files(source_dir: &Path, destination_dir: &Path) {
    let wasm_src = source_dir.join("taste_explorer.wasm");
    fs::copy(&wasm_src, destination_dir.join("taste_explorer.wasm")).unwrap();

    let direct_manifest = source_dir.join("manifest.pb");
    let nested_manifest = source_dir
        .join("taste_explorer_manifest_pb")
        .join("manifest.pb");
    let manifest_src = if direct_manifest.is_file() {
        direct_manifest
    } else {
        nested_manifest
    };
    fs::copy(&manifest_src, destination_dir.join("manifest.pb")).unwrap();
}

async fn load_taste_explorer() -> (
    TempDir,
    ExtensionHandler,
    Arc<Extension>,
    Arc<MockHostReplyHandler>,
) {
    let temp_dir = TempDir::new("taste_explorer_wasm_test").unwrap();
    let extensions_dir = temp_dir.path().join("extensions");
    let target_dir = extensions_dir.join(PACKAGE_NAME);
    let tmp_dir = temp_dir.path().join("tmp");
    let cache_dir = temp_dir.path().join("cache");
    fs::create_dir_all(&target_dir).unwrap();
    fs::create_dir_all(&tmp_dir).unwrap();
    fs::create_dir_all(&cache_dir).unwrap();

    let source_dir = find_extension_source_dir();
    copy_unpacked_files(&source_dir, &target_dir);

    let handler = ExtensionHandler::new(extensions_dir, tmp_dir, cache_dir);
    let reply_handler = Arc::new(MockHostReplyHandler::new());
    handler.set_reply_handler(reply_handler.clone());
    handler
        .load_extension(&target_dir.join("manifest.pb"), true)
        .await
        .unwrap();

    let extension = handler.get_extension(PACKAGE_NAME).unwrap();
    let start = std::time::Instant::now();
    while !extension.get_extension_detail().has_started && start.elapsed() < Duration::from_secs(10)
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    (temp_dir, handler, extension, reply_handler)
}

#[tokio::test]
async fn test_wasm_extension_registers_preferences() {
    let (_temp, _handler, extension, reply_handler) = load_taste_explorer().await;

    let registered = reply_handler.registered_pref_ids();

    assert!(extension.get_extension_detail().has_started);
    assert!(registered.contains(&"use_metadata_lite_mode".to_string()));
    assert!(registered.contains(&"vibe_preference".to_string()));
    assert!(registered.contains(&"language_mode".to_string()));
    assert!(registered.contains(&"preferred_languages".to_string()));
    assert!(registered.contains(&"time_context".to_string()));
    assert!(registered.contains(&"cluster_count".to_string()));
    assert!(!registered.contains(&"timezone_offset_hours".to_string()));
}

#[tokio::test]
async fn test_wasm_requested_playlists_returns_clustered_mixes() {
    let (_temp, _handler, extension, _reply_handler) = load_taste_explorer().await;

    let response = extension
        .get_playlists(RequestedPlaylistsRequest { refresh: false })
        .await
        .unwrap();

    assert_eq!(response.playlists.len(), 3);
    assert!(response.playlists.iter().any(|playlist| {
        playlist.playlist_id.as_deref() == Some("app.moosync.taste_explorer:taste_language_mix")
    }));
}

#[tokio::test]
async fn test_wasm_recommendations_audio_ml_mode() {
    let (_temp, _handler, extension, reply_handler) = load_taste_explorer().await;
    reply_handler.set_bool_pref("use_metadata_lite_mode", false);

    let response = extension
        .get_recommendations(RequestedRecommendationsRequest {
            refresh: false,
            related_songs: Vec::new(),
            ..Default::default()
        })
        .await
        .unwrap();

    assert!(!response.songs.is_empty());
}

#[tokio::test]
async fn test_wasm_recommendations_metadata_lite_toggle() {
    let (_temp, _handler, extension, reply_handler) = load_taste_explorer().await;
    reply_handler.set_bool_pref("use_metadata_lite_mode", true);
    extension
        .preference_changed(PreferenceChangedRequest {
            preference: Some(PreferenceArgs {
                key: "use_metadata_lite_mode".to_string(),
                value: Some(Struct::default()),
            }),
        })
        .await
        .unwrap();

    let response = extension
        .get_recommendations(RequestedRecommendationsRequest {
            refresh: false,
            related_songs: Vec::new(),
            ..Default::default()
        })
        .await
        .unwrap();

    assert!(!response.songs.is_empty());
}

#[tokio::test]
async fn test_wasm_playlist_songs_populates_cluster_mix() {
    let (_temp, _handler, extension, _reply_handler) = load_taste_explorer().await;

    let response = extension
        .get_playlist_songs(RequestedPlaylistSongsRequest {
            id: "taste_late_night_lowkey".to_string(),
            refresh: false,
            page_token: None,
        })
        .await
        .unwrap();

    assert!(!response.songs.is_empty());
}

#[tokio::test]
async fn test_wasm_context_menu_builds_saved_playlist() {
    let (_temp, _handler, extension, reply_handler) = load_taste_explorer().await;
    let seed = make_song("seed_1", "Midnight Walk", "Chill Artist", "lo-fi");
    let menu = extension
        .get_song_context_menu(RequestedSongContextMenuRequest { songs: vec![seed] })
        .await
        .unwrap();
    let action_id = menu.menu.unwrap().action_id;

    extension
        .context_menu_action(ContextMenuActionRequest { action_id })
        .await
        .unwrap();

    let created = reply_handler.created_playlists.lock().unwrap();
    let populated = reply_handler.added_to_playlists.lock().unwrap();
    assert_eq!(created.len(), 1);
    assert!(created[0].playlist_name.contains("Midnight Walk"));
    assert_eq!(populated.len(), 1);
    assert!(!populated[0].1.is_empty());
}
