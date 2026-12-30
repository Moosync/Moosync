use std::collections::HashSet;

use database::Database;
use songs_proto::moosync::types::{
    AnalyticsQueryOptions, AnalyticsSortBy, GetSongOptions, ListeningHistoryEntry, Playlist, Song,
    SongType,
};

use crate::playlists::is_taste_mix_playlist_id;

const FAVORITES_PLAYLIST_ID: &str = "favorites";
const HISTORY_PAGE_SIZE: u32 = 100;
const MAX_HISTORY_ENTRIES: usize = 250;
const MAX_LIBRARY_CANDIDATES: usize = 500;
const MAX_PLAYLIST_TASTE_SONGS: usize = 300;

/// The listening data recommendations are based on.
#[derive(Debug, Default)]
pub(crate) struct LibrarySnapshot {
    pub history: Vec<ListeningHistoryEntry>,
    pub favorites: Vec<Song>,
    pub playlist_songs: Vec<Song>,
    pub songs: Vec<Song>,
}

impl LibrarySnapshot {
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn load(database: &Database) -> Self {
        Self {
            history: load_listening_history(database).await,
            favorites: load_favorite_songs(database).await,
            playlist_songs: load_saved_playlist_songs(database).await,
            songs: load_library_songs(database).await,
        }
    }
}

/// Leaves out local songs that were removed from the library after a mix was
/// saved.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) async fn without_removed_songs(database: &Database, mut songs: Vec<Song>) -> Vec<Song> {
    let local_ids: Vec<String> = songs.iter().filter_map(local_song_id).collect();
    if local_ids.is_empty() {
        return songs;
    }
    match database.get_existing_song_ids(&local_ids).await {
        Ok(existing) => {
            songs.retain(|song| local_song_id(song).is_none_or(|id| existing.contains(&id)));
        }
        Err(error) => tracing::error!("Failed to look for removed songs: {:?}", error),
    }
    songs
}

#[tracing::instrument(level = "trace", skip_all)]
fn local_song_id(song: &Song) -> Option<String> {
    let inner = song.song.as_ref()?;
    (inner.r#type() == SongType::Local)
        .then(|| inner.id.clone())
        .flatten()
}

/// Removes data that recommendations never use from a song.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn without_lyrics(mut song: Song) -> Song {
    if let Some(inner) = song.song.as_mut() {
        inner.lyrics = None;
    }
    song
}

#[tracing::instrument(level = "debug", skip_all)]
async fn load_listening_history(database: &Database) -> Vec<ListeningHistoryEntry> {
    let mut entries = Vec::new();
    let mut page_token: Option<String> = None;

    while entries.len() < MAX_HISTORY_ENTRIES {
        let options = AnalyticsQueryOptions {
            limit: Some(HISTORY_PAGE_SIZE),
            page_token: page_token.clone(),
            sort_by: Some(AnalyticsSortBy::LastPlayed as i32),
            ..Default::default()
        };
        let response = match database.get_listening_history(options).await {
            Ok(response) => response,
            Err(error) => {
                tracing::error!("Failed to load listening history: {:?}", error);
                break;
            }
        };
        entries.extend(response.entries.into_iter().filter_map(|mut entry| {
            entry.song = Some(without_lyrics(entry.song?));
            Some(entry)
        }));
        page_token = response.next_page_token;
        if page_token.is_none() {
            break;
        }
    }

    entries.truncate(MAX_HISTORY_ENTRIES);
    entries
}

#[tracing::instrument(level = "debug", skip_all)]
async fn load_songs(database: &Database, options: GetSongOptions) -> Vec<Song> {
    match database.get_songs_by_options(options).await {
        Ok(songs) => songs.into_iter().map(without_lyrics).collect(),
        Err(error) => {
            tracing::error!("Failed to load songs for recommendations: {:?}", error);
            Vec::new()
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn load_playlist_songs(database: &Database, playlist_id: &str) -> Vec<Song> {
    let options = GetSongOptions {
        playlist: Some(Playlist {
            playlist_id: Some(playlist_id.to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    load_songs(database, options).await
}

#[tracing::instrument(level = "debug", skip_all)]
async fn load_favorite_songs(database: &Database) -> Vec<Song> {
    load_playlist_songs(database, FAVORITES_PLAYLIST_ID).await
}

#[tracing::instrument(level = "trace", skip_all)]
fn is_saved_playlist(playlist: &Playlist) -> bool {
    let from_extension = playlist
        .extension
        .as_deref()
        .is_some_and(|extension| !extension.is_empty());
    let id = playlist.playlist_id.as_deref();
    !from_extension && id != Some(FAVORITES_PLAYLIST_ID) && !is_taste_mix_playlist_id(id)
}

#[tracing::instrument(level = "debug", skip_all)]
async fn load_saved_playlist_songs(database: &Database) -> Vec<Song> {
    let playlists = match database.get_playlists(Playlist::default(), false).await {
        Ok(playlists) => playlists,
        Err(error) => {
            tracing::error!("Failed to load playlists for recommendations: {:?}", error);
            return Vec::new();
        }
    };
    let saved_ids = playlists
        .into_iter()
        .filter(is_saved_playlist)
        .filter_map(|playlist| playlist.playlist_id);
    let mut songs = Vec::new();
    let mut seen_ids = HashSet::new();

    for playlist_id in saved_ids {
        for song in load_playlist_songs(database, &playlist_id).await {
            let id = song.song.as_ref().and_then(|inner| inner.id.clone());
            if seen_ids.insert(id) {
                songs.push(song);
            }
            if songs.len() >= MAX_PLAYLIST_TASTE_SONGS {
                return songs;
            }
        }
    }
    songs
}

#[tracing::instrument(level = "debug", skip_all)]
async fn load_library_songs(database: &Database) -> Vec<Song> {
    let mut songs = load_songs(database, GetSongOptions::default()).await;
    songs.truncate(MAX_LIBRARY_CANDIDATES);
    songs
}
