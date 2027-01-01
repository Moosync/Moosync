use std::{
    collections::HashSet,
    error::Error,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use database::Database;
use file_scanner::{PlaylistSongId, ScannerHolder};
#[cfg(not(target_os = "android"))]
use platform_dirs::UserDirs;
use preferences::{
    keys::{
        ARTIST_SPLITTER, DEFAULT_ARTIST_SPLITTER, DEFAULT_MIN_SONG_DURATION_SECS,
        EXCLUDE_MUSIC_PATHS, MIN_SONG_DURATION, MUSIC_PATHS, PreferenceItemExt, SCAN_INTERVAL,
        SCAN_THREADS,
    },
    preferences::PreferenceConfig,
};
use songs_proto::moosync::types::{
    GetSongOptions, InnerSong, Playlist, SearchableSong, Song, SongType,
};
use tokio::{
    task::JoinHandle,
    time::{Duration, sleep},
};
use tracing::Instrument;

use super::Hook;
use crate::StateManager;

pub struct ScannerHook;

impl Default for ScannerHook {
    fn default() -> Self { Self::new() }
}

impl ScannerHook {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self { Self }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn save_scanned_playlists(
    database: Arc<Database>,
    playlists: Vec<(Playlist, Vec<PlaylistSongId>)>,
) {
    for (playlist, song_identifiers) in playlists {
        let mut playlist_songs = Vec::new();
        for identifier in song_identifiers {
            if let Some(song) = resolve_or_create_playlist_song(&database, identifier).await {
                playlist_songs.push(song);
            }
        }
        if let Err(e) = database
            .create_playlist_with_songs(playlist, &playlist_songs)
            .await
        {
            tracing::error!("Failed to create playlist with songs: {:?}", e);
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn save_scanned_songs(
    database: Arc<Database>,
    playlist_id: Option<String>,
    songs: Vec<Song>,
) {
    let songs = match database.insert_songs(songs).await {
        Ok(songs) => songs,
        Err(e) => {
            tracing::error!("Failed to insert scanned songs: {:?}", e);
            return;
        }
    };
    if let Some(playlist_id) = playlist_id
        && let Err(e) = database.add_to_playlist(&playlist_id, &songs).await
    {
        tracing::error!(
            "Failed to add scanned songs to playlist {}: {:?}",
            playlist_id,
            e
        );
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn remove_missing_scanned_songs(database: Arc<Database>, scanned_paths: HashSet<String>) {
    if let Err(e) = database.remove_songs_not_in_paths(&scanned_paths).await {
        tracing::error!("Failed to remove missing scanned songs: {:?}", e);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn load_artist_splitter(preferences: &PreferenceConfig) -> String {
    preferences
        .load(&ARTIST_SPLITTER)
        .value::<String>()
        .unwrap_or_else(|| DEFAULT_ARTIST_SPLITTER.to_string())
}

#[tracing::instrument(level = "debug", skip_all)]
fn load_min_song_duration(preferences: &PreferenceConfig) -> i64 {
    preferences
        .load(&MIN_SONG_DURATION)
        .value::<i32>()
        .unwrap_or(DEFAULT_MIN_SONG_DURATION_SECS)
        .max(0) as i64
}

#[tracing::instrument(level = "debug", skip_all)]
async fn sync_music_paths(
    key: String,
    scanner: Arc<ScannerHolder>,
    preferences: Arc<PreferenceConfig>,
    database: Arc<Database>,
) {
    #[cfg_attr(target_os = "android", allow(unused_mut))]
    let mut scan_dirs = preferences
        .load(&MUSIC_PATHS)
        .value::<Vec<String>>()
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect::<Vec<_>>();

    // The Files app exposes the documents folder, so it always holds music.
    #[cfg(target_os = "ios")]
    if let Some(user_dirs) = UserDirs::new() {
        scan_dirs.push(user_dirs.document_dir);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if scan_dirs.is_empty()
        && let Some(user_dirs) = UserDirs::new()
    {
        scan_dirs.push(user_dirs.music_dir);
    }

    let exclude_dirs = preferences
        .load(&EXCLUDE_MUSIC_PATHS)
        .value::<Vec<String>>()
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect::<Vec<_>>();

    let threads = preferences.load(&SCAN_THREADS).value::<i32>().unwrap_or(0);

    scanner.set_scan_dirs(scan_dirs.clone());
    scanner.set_exclude_dirs(exclude_dirs);
    scanner.set_scan_threads(threads);
    scanner.set_artist_split(load_artist_splitter(&preferences));
    scanner.set_min_song_duration(load_min_song_duration(&preferences));

    if key == MUSIC_PATHS.id
        && !scan_dirs.is_empty()
        && let Err(e) = database.remove_songs_outside_directories(&scan_dirs).await
    {
        tracing::error!("Failed to clean up songs: {:?}", e);
    }
    if (key == MUSIC_PATHS.id || key == EXCLUDE_MUSIC_PATHS.id)
        && (!scan_dirs.is_empty() || cfg!(target_os = "android"))
        && let Err(e) = scanner.start_scan().await
    {
        tracing::error!("Scan failed: {:?}", e);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn update_periodic_scan(
    interval_mins: i32,
    scanner: Arc<ScannerHolder>,
    periodic_task: &mut Option<JoinHandle<()>>,
) {
    if let Some(handle) = periodic_task.take() {
        handle.abort();
    }

    if interval_mins <= 0 {
        return;
    }

    *periodic_task = Some(tokio::spawn(
        async move {
            loop {
                sleep(Duration::from_secs(interval_mins as u64 * 60)).await;
                if let Err(e) = scanner.start_scan().await {
                    tracing::error!("Periodic scan failed: {:?}", e);
                }
            }
        }
        .in_current_span(),
    ));
}

#[async_trait]
impl Hook for ScannerHook {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_startup(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let scanner = state_manager.plugins.get::<ScannerHolder>();
        let preferences = state_manager.plugins.get::<PreferenceConfig>();
        let database = state_manager.plugins.get::<Database>();

        scanner.set_artist_split(load_artist_splitter(&preferences));
        scanner.set_min_song_duration(load_min_song_duration(&preferences));
        let thumbnail_dir = state_manager.get_cache_dir().join("thumbnails");
        let _ = std::fs::create_dir_all(&thumbnail_dir);
        scanner.set_thumbnail_dir(thumbnail_dir);

        let db = database.clone();
        scanner.set_on_playlist(move |playlists| {
            save_scanned_playlists(db.clone(), playlists).in_current_span()
        });

        let db = database.clone();
        scanner.set_on_song(move |playlist_id, songs| {
            save_scanned_songs(db.clone(), playlist_id, songs).in_current_span()
        });

        let db = database.clone();
        scanner.set_on_scan_complete(move |scanned_paths| {
            remove_missing_scanned_songs(db.clone(), scanned_paths).in_current_span()
        });

        preferences.on_preference_changed.listen_filtered_immediate(
            {
                let database = database.clone();
                let scanner = scanner.clone();
                let preferences = preferences.clone();
                move |key| {
                    tokio::spawn(
                        sync_music_paths(
                            key,
                            scanner.clone(),
                            preferences.clone(),
                            database.clone(),
                        )
                        .in_current_span(),
                    );
                }
            },
            vec![MUSIC_PATHS.id.clone()],
        );

        preferences.on_preference_changed.listen_filtered(
            {
                let database = database.clone();
                let scanner = scanner.clone();
                let preferences = preferences.clone();
                move |key| {
                    tokio::spawn(
                        sync_music_paths(
                            key,
                            scanner.clone(),
                            preferences.clone(),
                            database.clone(),
                        )
                        .in_current_span(),
                    );
                }
            },
            vec![EXCLUDE_MUSIC_PATHS.id.clone(), SCAN_THREADS.id.clone()],
        );

        preferences.on_preference_changed.listen_filtered(
            {
                let scanner = scanner.clone();
                let preferences = preferences.clone();
                move |key| {
                    let scanner = scanner.clone();
                    let preferences = preferences.clone();
                    tokio::spawn(
                        async move {
                            if key == ARTIST_SPLITTER.id {
                                let artist_split = load_artist_splitter(&preferences);
                                scanner.set_artist_split(artist_split);
                            } else if key == MIN_SONG_DURATION.id {
                                let min_duration = load_min_song_duration(&preferences);
                                scanner.set_min_song_duration(min_duration);
                            }
                            if (!scanner.get_scan_dirs().is_empty() || cfg!(target_os = "android"))
                                && let Err(e) = scanner.start_scan().await
                            {
                                tracing::error!("Rescan after {} change failed: {:?}", key, e);
                            }
                        }
                        .in_current_span(),
                    );
                }
            },
            vec![ARTIST_SPLITTER.id.clone(), MIN_SONG_DURATION.id.clone()],
        );

        let periodic_task = Arc::new(Mutex::new(None));
        preferences.on_preference_changed.listen_filtered_immediate(
            {
                let scanner = scanner.clone();
                let preferences = preferences.clone();
                move |_| {
                    let interval = preferences.load(&SCAN_INTERVAL).value::<i32>().unwrap_or(0);
                    if let Ok(mut guard) = periodic_task.lock() {
                        update_periodic_scan(interval, scanner.clone(), &mut guard);
                    }
                }
            },
            vec![SCAN_INTERVAL.id.clone()],
        );

        Ok(())
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn resolve_or_create_playlist_song(
    db: &Database,
    identifier: PlaylistSongId,
) -> Option<Song> {
    let opt = match &identifier {
        PlaylistSongId::Url(url) => GetSongOptions {
            song: Some(SearchableSong {
                playback_url: Some(songs_proto::moosync::types::PlaybackUrl {
                    url: url.clone(),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        },
        PlaylistSongId::Path(path) => GetSongOptions {
            song: Some(SearchableSong {
                path: Some(path.to_string_lossy().to_string()),
                ..Default::default()
            }),
            ..Default::default()
        },
    };

    let songs = match db.get_songs_by_options(opt).await {
        Ok(songs) => songs,
        Err(e) => {
            tracing::error!("Failed to get song by options: {:?}", e);
            return None;
        }
    };
    if let Some(song) = songs.into_iter().next() {
        return Some(song);
    }

    let (song_type, playback_url, path, title) = match identifier {
        PlaylistSongId::Url(url) => (
            SongType::Url.into(),
            Some(songs_proto::moosync::types::PlaybackUrl {
                url,
                ..Default::default()
            }),
            None,
            None,
        ),
        PlaylistSongId::Path(p) => {
            let path_str = p.to_string_lossy().to_string();
            let title = p
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| path_str.clone());
            (SongType::Local.into(), None, Some(path_str), Some(title))
        }
    };

    let inner_song = InnerSong {
        id: Some(uuid::Uuid::new_v4().to_string()),
        r#type: song_type,
        playback_url,
        path,
        title,
        ..Default::default()
    };

    let proto_song = Song {
        song: Some(inner_song),
        ..Default::default()
    };

    let inserted = match db.insert_songs(vec![proto_song]).await {
        Ok(inserted) => inserted,
        Err(e) => {
            tracing::error!("Failed to insert resolved playlist song: {:?}", e);
            return None;
        }
    };
    inserted.into_iter().next()
}

#[cfg(test)]
#[path = "scanner_test.rs"]
mod scanner_test;
