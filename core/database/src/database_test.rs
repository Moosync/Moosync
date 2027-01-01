use std::{
    collections::HashSet,
    fs,
    path::PathBuf,
    slice::{from_mut, from_ref},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use assertables::{assert_err, assert_len_eq_x, assert_ok, assert_some, assert_some_eq_x};
use prost::Message;
use rstest::rstest;
use songs_proto::moosync::types::{
    Album, AnalyticsQueryOptions, AnalyticsSortBy, Artist, Genre, GetSongOptions, InnerSong,
    LyricLine, Lyrics, PlaybackSource, PlaybackUrl, Playlist, SearchableSong, SmartPlaylistConfig,
    Song, SongType,
};
use sqlx::SqlitePool;
use tempdir::TempDir;
use tracing_test::traced_test;
use uuid::Uuid;

use crate::{PlaybackSessionRecord, database::Database};

struct TestDbContext {
    pub _temp_dir: TempDir,
    pub db: Database,
}

#[tracing::instrument(level = "debug", skip_all)]
async fn db_context() -> TestDbContext {
    let temp_dir = TempDir::new("moosync_test_db").expect("failed to create temp dir");
    let db_path = temp_dir.path().join("test.db");
    let db = Database::new(db_path).await;
    TestDbContext {
        _temp_dir: temp_dir,
        db,
    }
}

fn create_test_song(title: &str, path: &str) -> Song {
    Song {
        song: Some(InnerSong {
            id: None,
            title: Some(title.to_string()),
            path: Some(path.to_string()),
            song_cover_path_high: None,
            song_cover_path_low: None,
            date_added: None,
            size: Some(0.0),
            bitrate: Some(0.0),
            codec: None,
            duration: Some(songs_proto::duration_proto::google::protobuf::Duration {
                seconds: 300,
                nanos: 0,
            }),
            sample_rate: Some(0.0),
            lyrics: None,
            r#type: SongType::Local.into(),
            ..Default::default()
        }),
        album: Some(Album {
            album_id: None,
            album_name: Some("Test Album".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_id: None,
            artist_name: Some("Test Artist".to_string()),
            ..Default::default()
        }],
        genre: vec![Genre {
            genre_name: Some("Test Genre".to_string()),
            ..Default::default()
        }],
    }
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_insert_song() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    let test_song = create_test_song("Test Song", "/path/to/test.mp3");
    let result = db.insert_songs(vec![test_song]).await.unwrap();

    assert_len_eq_x!(&result, 1);
    let song = result[0].song.as_ref().unwrap();
    assert_some!(&song.id);
    assert_some_eq_x!(song.title.as_deref(), "Test Song");

    let album = result[0].album.as_ref().unwrap();
    assert_some!(&album.album_id);
    assert_some_eq_x!(album.album_name.as_deref(), "Test Album");

    assert_len_eq_x!(&result[0].artists, 1);
    assert_some!(&result[0].artists[0].artist_id);
    assert_some_eq_x!(result[0].artists[0].artist_name.as_deref(), "Test Artist");

    assert_len_eq_x!(&result[0].genre, 1);
    assert_some!(&result[0].genre[0].genre_id);
    assert_some_eq_x!(result[0].genre[0].genre_name.as_deref(), "Test Genre");
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_get_songs_by_options() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    db.insert_songs(vec![
        create_test_song("Song 1", "/path/to/song1.mp3"),
        create_test_song("Song 2", "/path/to/song2.mp3"),
        create_test_song("Different", "/path/to/different.mp3"),
    ])
    .await
    .unwrap();

    let options = GetSongOptions {
        song: Some(SearchableSong {
            title: Some("%Song%".to_string()),
            ..Default::default()
        }),
        inclusive: Some(true),
        ..Default::default()
    };

    let songs = db.get_songs_by_options(options).await.unwrap();
    assert_len_eq_x!(&songs, 2);
    assert!(
        songs
            .iter()
            .any(|s| s.song.as_ref().and_then(|is| is.title.as_deref()) == Some("Song 1"))
    );
    assert!(
        songs
            .iter()
            .any(|s| s.song.as_ref().and_then(|is| is.title.as_deref()) == Some("Song 2"))
    );

    let options = GetSongOptions {
        song: Some(SearchableSong {
            path: Some("/path/to/different.mp3".to_string()),
            ..Default::default()
        }),
        inclusive: Some(false),
        ..Default::default()
    };

    let songs = db.get_songs_by_options(options).await.unwrap();
    assert_len_eq_x!(&songs, 1);
    assert_some_eq_x!(
        songs[0].song.as_ref().and_then(|is| is.title.as_deref()),
        "Different"
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_update_song() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    // Insert a test song
    let songs = db
        .insert_songs(vec![create_test_song(
            "Original Title",
            "/path/to/original.mp3",
        )])
        .await
        .unwrap();
    let song_id = songs[0].song.clone().unwrap().id.clone().unwrap();

    // Update the song
    let updatable_song = InnerSong {
        id: Some(song_id.clone()),
        title: Some("Updated Title".to_string()),
        ..Default::default()
    };

    db.update_song(&updatable_song).await.unwrap();

    // Fetch the updated song
    let options = GetSongOptions {
        song: Some(SearchableSong {
            id: Some(song_id),
            ..Default::default()
        }),
        inclusive: Some(false),
        ..Default::default()
    };

    let updated_songs = db.get_songs_by_options(options).await.unwrap();
    assert_len_eq_x!(&updated_songs, 1);
    assert_eq!(
        updated_songs[0]
            .song
            .clone()
            .unwrap()
            .title
            .as_ref()
            .unwrap(),
        "Updated Title"
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_remove_songs() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    // Insert test songs
    let songs = db
        .insert_songs(vec![
            create_test_song("Song to Keep", "/path/to/keep.mp3"),
            create_test_song("Song to Remove", "/path/to/remove.mp3"),
        ])
        .await
        .unwrap();

    // Get IDs
    let keep_id = songs[0].song.clone().unwrap().id.clone().unwrap();
    let remove_id = songs[1].song.clone().unwrap().id.clone().unwrap();

    // Make sure we have 2 songs before removing
    let initial_songs = db
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong {
                r#type: Some(SongType::Local.into()),
                ..Default::default()
            }),
            inclusive: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_len_eq_x!(&initial_songs, 2);

    db.record_playback_session(PlaybackSessionRecord {
        song: &songs[0],
        started_at: 1000,
        listened_seconds: 60.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Manual,
        session_id: Some(1),
        replayed: false,
    })
    .await
    .unwrap();
    db.record_playback_session(PlaybackSessionRecord {
        song: &songs[1],
        started_at: 2000,
        listened_seconds: 120.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Manual,
        session_id: Some(1),
        replayed: false,
    })
    .await
    .unwrap();

    // Remove one song
    db.remove_songs(&[&remove_id]).await.unwrap();

    // Verify only one song remains
    let all_songs = db
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong {
                r#type: Some(SongType::Local.into()),
                ..Default::default()
            }),
            inclusive: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_len_eq_x!(&all_songs, 1);
    assert_eq!(
        all_songs[0].song.clone().unwrap().id.as_ref().unwrap(),
        &keep_id
    );

    let analytics = db
        .get_song_analytics(AnalyticsQueryOptions::default())
        .await
        .unwrap();
    let removed_song_analytics = analytics
        .songs
        .iter()
        .find(|song| song.song_id == remove_id);
    assert!(
        removed_song_analytics.is_some(),
        "Analytics for removed song should be preserved forever"
    );

    let kept_song_analytics = analytics.songs.iter().find(|song| song.song_id == keep_id);
    assert!(
        kept_song_analytics.is_some(),
        "Analytics for kept song should still exist"
    );

    // Try to fetch the removed song specifically
    let removed_options = GetSongOptions {
        song: Some(SearchableSong {
            id: Some(remove_id),
            ..Default::default()
        }),
        inclusive: Some(false),
        ..Default::default()
    };

    let removed_songs = db.get_songs_by_options(removed_options).await.unwrap();
    assert_len_eq_x!(&removed_songs, 0);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_playlist_operations() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    // Create a playlist
    let playlist = Playlist {
        playlist_id: None,
        playlist_name: "Test Playlist".to_string(),
        playlist_coverpath: None,
        playlist_path: None,
        playlist_desc: None,
        extension: None,
        icon: None,
        library_item: None,
        ..Default::default()
    };

    let playlist_id = db.create_playlist(playlist).await.unwrap();

    // Insert songs
    let songs = db
        .insert_songs(vec![
            create_test_song("Playlist Song 1", "/path/to/playlist1.mp3"),
            create_test_song("Playlist Song 2", "/path/to/playlist2.mp3"),
        ])
        .await
        .unwrap();

    // Add songs to playlist
    db.add_to_playlist(&playlist_id, &songs).await.unwrap();

    // Verify playlist songs were added
    let pl_songs = db
        .get_songs_by_options(GetSongOptions {
            playlist: Some(Playlist {
                playlist_id: Some(playlist_id.clone()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_len_eq_x!(&pl_songs, 2);

    // Get playlist entity
    let playlist_options = Playlist {
        playlist_id: Some(playlist_id.clone()),
        ..Default::default()
    };

    let result = db
        .get_playlists(playlist_options.clone(), false)
        .await
        .unwrap();

    // The result is returned as a Playlists variant
    let playlists_list = result;
    assert_len_eq_x!(&playlists_list, 1);
    let playlist = &playlists_list[0];

    // Verify we can access the playlist's properties
    assert!(playlist.playlist_name.contains("Test Playlist"));

    // Remove one song from playlist
    let song_id_to_remove = songs[0].song.clone().unwrap().id.clone().unwrap();
    db.remove_from_playlist(&playlist_id, &[song_id_to_remove])
        .await
        .unwrap();

    // Verify song was removed from playlist
    let pl_songs_after = db
        .get_songs_by_options(GetSongOptions {
            playlist: Some(Playlist {
                playlist_id: Some(playlist_id.clone()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_len_eq_x!(&pl_songs_after, 1);
    assert_eq!(
        pl_songs_after[0].song.as_ref().unwrap().id,
        songs[1].song.as_ref().unwrap().id
    );

    // Delete the playlist
    db.remove_playlist(&playlist_id).await.unwrap();

    // Verify playlist is gone
    let all_playlists = db.get_playlists(Playlist::default(), true).await.unwrap();

    let playlists_list = all_playlists;
    assert_len_eq_x!(&playlists_list, 0);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_album_operations() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    // Insert songs with the same album
    db.insert_songs(vec![
        create_test_song("Album Song 1", "/path/to/album1.mp3"),
        create_test_song("Album Song 2", "/path/to/album2.mp3"),
    ])
    .await
    .unwrap();

    // Get the album
    let album_options = Album {
        album_name: Some("Test Album".to_string()),
        ..Default::default()
    };

    let result = db.get_albums(album_options.clone(), false).await.unwrap();

    // The result is returned as an Albums variant
    let albums_list = result;
    assert_len_eq_x!(&albums_list, 1);
    let album = &albums_list[0];

    // Verify we can access the album's properties
    assert!(album.album_name.as_deref().unwrap().contains("Test Album"));

    let mut album_to_update = Album {
        album_name: Some("Test Album".to_string()),
        year: Some("2023".to_string()),
        ..Default::default()
    };

    // First get the album ID
    let albums = db.get_albums(album_options, false).await.unwrap();

    let albums_list = albums;
    let album_id = albums_list[0].album_id.clone().unwrap();

    album_to_update.album_id = Some(album_id.clone());
    db.update_album(album_to_update).await.unwrap();

    // Verify update
    let updated_album = db
        .get_albums(
            Album {
                album_id: Some(album_id),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap();

    let updated_albums_list = updated_album;
    let year = updated_albums_list[0].year.as_deref().unwrap();

    assert_eq!(year, "2023");
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_artist_operations() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    // Insert songs with the same artist
    db.insert_songs(vec![
        create_test_song("Artist Song 1", "/path/to/artist1.mp3"),
        create_test_song("Artist Song 2", "/path/to/artist2.mp3"),
    ])
    .await
    .unwrap();

    // Get the artist
    let artist_options = Artist {
        artist_name: Some("Test Artist".to_string()),
        ..Default::default()
    };

    let result = db.get_artists(artist_options.clone(), false).await.unwrap();

    // The result is returned as an Artists variant
    let artists_list = result;
    assert!(
        !artists_list.is_empty(),
        "Should return at least one artist"
    );
    let artist = &artists_list[0];

    // Verify we can access the artist's properties
    assert!(
        artist
            .artist_name
            .as_deref()
            .unwrap()
            .contains("Test Artist")
    );

    let mut artist_to_update = Artist {
        artist_name: Some("Test Artist".to_string()),
        artist_coverpath: Some("https://example.com/cover.jpg".to_string()),
        ..Default::default()
    };

    // First get the artist ID
    let artists = db.get_artists(artist_options, false).await.unwrap();

    let artists_list = artists;
    assert!(
        !artists_list.is_empty(),
        "Artists array should not be empty"
    );

    let artist_id = artists_list[0].artist_id.clone().unwrap();
    assert!(
        !artist_id.empty_or_whitespace(),
        "artistId should not be empty"
    );

    artist_to_update.artist_id = Some(artist_id.clone());
    db.update_artist(artist_to_update).await.unwrap();

    // Verify update
    let updated_artist = db
        .get_artists(
            Artist {
                artist_id: Some(artist_id.clone()),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap();

    let updated_artists_list = updated_artist;
    assert!(
        !updated_artists_list.is_empty(),
        "Updated artists array should not be empty"
    );

    // Check if the update was successful by verifying the artist_id matches
    let retrieved_id = updated_artists_list[0]
        .artist_id
        .as_deref()
        .expect("artistId should exist");

    assert_eq!(
        retrieved_id, artist_id,
        "Retrieved artist ID should match the one we set"
    );
    assert_eq!(
        updated_artists_list[0].artist_coverpath.as_deref(),
        Some("https://example.com/cover.jpg")
    );
}

trait EmptyOrWhitespace {
    fn empty_or_whitespace(&self) -> bool;
}

impl EmptyOrWhitespace for String {
    fn empty_or_whitespace(&self) -> bool { self.trim().is_empty() }
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_search() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    // Insert variety of entities
    db.insert_songs(vec![
        create_test_song("Searchable Song", "/path/to/searchable.mp3"),
        create_test_song("Another Track", "/path/to/track.mp3"),
    ])
    .await
    .unwrap();

    // Create a searchable playlist
    let playlist = Playlist {
        playlist_id: None,
        playlist_name: "Searchable Playlist".to_string(),
        playlist_coverpath: None,
        playlist_path: None,
        ..Default::default()
    };

    db.create_playlist(playlist).await.unwrap();

    // Search for "Search"
    let search_results = db.search_all("Search").await.unwrap();

    assert!(!search_results.songs.is_empty());
    assert!(!search_results.playlists.is_empty());

    assert!(search_results.songs.iter().any(|s| {
        s.song
            .clone()
            .unwrap()
            .title
            .as_ref()
            .unwrap()
            .contains("Searchable")
    }));

    assert!(
        search_results
            .playlists
            .iter()
            .any(|p| p.playlist_name.contains("Searchable"))
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_analytics() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    // Insert a song
    let songs = db
        .insert_songs(vec![create_test_song(
            "Analytics Test",
            "/path/to/analytics.mp3",
        )])
        .await
        .unwrap();

    let song_id = songs[0].song.clone().unwrap().id.unwrap();

    db.record_playback_session(PlaybackSessionRecord {
        song: &songs[0],
        started_at: 1000,
        listened_seconds: 120.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Manual,
        session_id: Some(1),
        replayed: false,
    })
    .await
    .unwrap();
    db.record_playback_session(PlaybackSessionRecord {
        song: &songs[0],
        started_at: 2000,
        listened_seconds: 180.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Manual,
        session_id: Some(1),
        replayed: false,
    })
    .await
    .unwrap();

    let analytics = db
        .get_song_analytics(AnalyticsQueryOptions::default())
        .await
        .unwrap();

    assert!(
        !analytics.songs.is_empty(),
        "Analytics should contain songs"
    );

    let song_analytics = analytics
        .songs
        .iter()
        .find(|song| song.song_id.as_str() == song_id.as_str());

    assert!(song_analytics.is_some(), "Song should be in analytics data");
    assert_eq!(song_analytics.unwrap().play_time, 300.0);
    assert_eq!(song_analytics.unwrap().play_count, 2);
    if let Some(listen_time) = song_analytics {
        assert!(listen_time.play_time > 0.0, "Play time should be recorded");
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_db_creation_and_playlist() {
    let temp_dir = TempDir::new("moosync_test_dir").expect("failed to create temp dir");
    let base_dir = temp_dir.path().join("sub_db_dir");
    assert!(!base_dir.exists());

    // Database::new() creates directory
    let db = Database::new(base_dir.clone()).await;
    assert!(base_dir.exists());

    // Create playlist without ID
    let pl_no_id = Playlist {
        playlist_name: "No ID Playlist".to_string(),
        ..Default::default()
    };
    let id_1 = db.create_playlist(pl_no_id).await.unwrap();
    assert!(!id_1.is_empty());

    // Create playlist without Name (should default to "New playlist")
    let pl_no_name = Playlist {
        playlist_id: Some(Uuid::new_v4().to_string()),
        playlist_name: "".to_string(),
        ..Default::default()
    };
    let id_2 = db.create_playlist(pl_no_name).await.unwrap();

    // Fetch and verify name
    let entity_res = db
        .get_playlists(
            Playlist {
                playlist_id: Some(id_2),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap();
    let playlists_list = entity_res;
    assert_len_eq_x!(&playlists_list, 1);
    assert_eq!(&playlists_list[0].playlist_name, "New playlist");

    // With Path (Duplicate check)
    let unique_path = "/path/to/unique_playlist".to_string();
    let pl_path_1 = Playlist {
        playlist_name: "Playlist Path 1".to_string(),
        playlist_path: Some(unique_path.clone()),
        ..Default::default()
    };
    let pl_path_id_1 = db.create_playlist(pl_path_1).await.unwrap();

    let pl_path_2 = Playlist {
        playlist_name: "Playlist Path 2 (Duplicate Path)".to_string(),
        playlist_path: Some(unique_path),
        ..Default::default()
    };
    let pl_path_id_2 = db.create_playlist(pl_path_2).await.unwrap();
    assert_eq!(pl_path_id_1, pl_path_id_2);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_is_song_in_playlist() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    let playlist_id = db
        .create_playlist(Playlist {
            playlist_name: "PL".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    let song = create_test_song("Song", "/path/song.mp3");
    let inserted = db.insert_songs(vec![song]).await.unwrap();
    let song_id = inserted[0].song.clone().unwrap().id.unwrap();

    // False when not in playlist
    assert!(
        !db.is_song_in_playlist(&playlist_id, &song_id)
            .await
            .unwrap()
    );

    // True when in playlist
    db.add_to_playlist(&playlist_id, &inserted).await.unwrap();
    assert!(
        db.is_song_in_playlist(&playlist_id, &song_id)
            .await
            .unwrap()
    );

    // False for non-existent IDs
    assert!(
        !db.is_song_in_playlist("non_existent_pl", &song_id)
            .await
            .unwrap()
    );
    assert!(
        !db.is_song_in_playlist(&playlist_id, "non_existent_song")
            .await
            .unwrap()
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_insert_songs_edge_cases() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    // Song is None (should be skipped)
    let song_none = Song {
        song: None,
        ..Default::default()
    };
    let res = db.insert_songs(vec![song_none]).await.unwrap();
    assert_len_eq_x!(&res, 1);

    // Create an entity first
    let song_1 = Song {
        song: Some(InnerSong {
            title: Some("Song 1".to_string()),
            path: Some("/path/1".to_string()),
            ..Default::default()
        }),
        album: Some(Album {
            album_name: Some("Common Album".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Common Artist".to_string()),
            ..Default::default()
        }],
        genre: vec![Genre {
            genre_name: Some("Common Genre".to_string()),
            ..Default::default()
        }],
    };

    let inserted_1 = db.insert_songs(vec![song_1]).await.unwrap();
    let album_id = inserted_1[0]
        .album
        .as_ref()
        .unwrap()
        .album_id
        .clone()
        .unwrap();
    let artist_id = inserted_1[0].artists[0].artist_id.clone().unwrap();
    let genre_id = inserted_1[0].genre[0].genre_id.clone().unwrap();

    // Insert another song sharing the same album, artist, genre names
    let song_2 = Song {
        song: Some(InnerSong {
            title: Some("Song 2".to_string()),
            path: Some("/path/2".to_string()),
            ..Default::default()
        }),
        album: Some(Album {
            album_name: Some("Common Album".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Common Artist".to_string()),
            ..Default::default()
        }],
        genre: vec![Genre {
            genre_name: Some("Common Genre".to_string()),
            ..Default::default()
        }],
    };

    let inserted_2 = db.insert_songs(vec![song_2]).await.unwrap();
    let album_id_2 = inserted_2[0]
        .album
        .as_ref()
        .unwrap()
        .album_id
        .clone()
        .unwrap();
    let artist_id_2 = inserted_2[0].artists[0].artist_id.clone().unwrap();
    let genre_id_2 = inserted_2[0].genre[0].genre_id.clone().unwrap();

    assert_eq!(album_id, album_id_2);
    assert_eq!(artist_id, artist_id_2);
    assert_eq!(genre_id, genre_id_2);

    let song_update = Song {
        song: Some(InnerSong {
            title: Some("Updated Song 2".to_string()),
            path: Some("/path/2".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let _ = db.insert_songs(vec![song_update]).await.unwrap();

    let fetched = db
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong {
                path: Some("/path/2".to_string()),
                ..Default::default()
            }),
            inclusive: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();

    assert_len_eq_x!(&fetched, 1);
    assert_eq!(
        fetched[0].song.as_ref().unwrap().title.as_ref().unwrap(),
        "Updated Song 2"
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_files_not_in_db() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    // Empty input
    let empty_res = db.files_not_in_db(vec![]).await.unwrap();
    assert!(empty_res.is_empty());

    // Insert some files
    db.insert_songs(vec![
        create_test_song("Song 1", "/path/to/song1.mp3"),
        create_test_song("Song 2", "/path/to/song2.mp3"),
    ])
    .await
    .unwrap();

    // Matching path and size -> already in DB, so it should NOT be returned
    let files = vec![(PathBuf::from("/path/to/song1.mp3"), 0.0)];
    let res = db.files_not_in_db(files).await.unwrap();
    assert!(res.is_empty());

    // Path matches but size differs -> treated as modified / not in DB with
    // this size
    let files_mismatch = vec![(PathBuf::from("/path/to/song1.mp3"), 100.0)];
    let res_mismatch = db.files_not_in_db(files_mismatch).await.unwrap();
    assert_len_eq_x!(&res_mismatch, 1);
    assert_eq!(res_mismatch[0].0.to_str().unwrap(), "/path/to/song1.mp3");
    assert_eq!(res_mismatch[0].1, 100.0);

    // New file not in DB -> should return it
    let new_files = vec![(PathBuf::from("/path/to/new_song.mp3"), 0.0)];
    let res_new = db.files_not_in_db(new_files).await.unwrap();
    assert_len_eq_x!(&res_new, 1);
    assert_eq!(res_new[0].0.to_str().unwrap(), "/path/to/new_song.mp3");

    // Chunking logic check (> 998 files)
    let mut big_list = Vec::new();
    for i in 0..1005 {
        big_list.push((PathBuf::from(format!("/path/to/song_{}.mp3", i)), 0.0));
    }
    let res_big = db.files_not_in_db(big_list.clone()).await.unwrap();
    assert_len_eq_x!(&res_big, 1005);

    // Insert one of the big list files and check (should return 1004 files)
    db.insert_songs(vec![create_test_song("Song 999", "/path/to/song_999.mp3")])
        .await
        .unwrap();
    let res_big_with_match = db.files_not_in_db(big_list).await.unwrap();
    assert_len_eq_x!(&res_big_with_match, 1004);
    assert!(
        !res_big_with_match
            .iter()
            .any(|(p, _)| p.to_str().unwrap() == "/path/to/song_999.mp3")
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_export_playlist() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    // Non-existent playlist
    let err_res = db.export_playlist("non_existent").await;
    assert_err!(&err_res);
    assert!(
        err_res
            .unwrap_err()
            .to_string()
            .contains("Playlist not found")
    );

    // Create a playlist
    let playlist = Playlist {
        playlist_name: "Export PL".to_string(),
        ..Default::default()
    };
    let playlist_id = db.create_playlist(playlist).await.unwrap();

    // Local song
    let local_song = Song {
        song: Some(InnerSong {
            title: Some("Local Song".to_string()),
            path: Some("/local/track.mp3".to_string()),
            duration: Some(songs_proto::duration_proto::google::protobuf::Duration {
                seconds: 180,
                nanos: 0,
            }),
            song_cover_path_high: Some("/cover/high.jpg".to_string()),
            r#type: SongType::Local.into(),
            ..Default::default()
        }),
        album: Some(Album {
            album_name: Some("Local Album".to_string()),
            ..Default::default()
        }),
        genre: vec![Genre {
            genre_name: Some("Pop".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };

    // Remote song
    let remote_song = Song {
        song: Some(InnerSong {
            title: Some("Remote Song".to_string()),
            url: Some("https://example.com/stream.mp3".to_string()),
            duration: Some(songs_proto::duration_proto::google::protobuf::Duration {
                seconds: 240,
                nanos: 0,
            }),
            r#type: SongType::Url.into(),
            ..Default::default()
        }),
        ..Default::default()
    };

    let inserted = db
        .insert_songs(vec![local_song, remote_song])
        .await
        .unwrap();
    db.add_to_playlist(&playlist_id, &inserted).await.unwrap();

    let export = db.export_playlist(&playlist_id).await.unwrap();

    // Verify format
    assert!(export.starts_with("#EXTM3U"));
    assert!(export.contains("#PLAYLIST:Export PL"));

    // Check local song entry
    assert!(export.contains("#EXTINF:180,Local Song"));
    assert!(export.contains("#EXTALB:Local Album"));
    assert!(export.contains("#EXTGENRE:Pop"));
    assert!(export.contains("#EXTIMG:/cover/high.jpg"));
    assert!(export.contains("file:///local/track.mp3"));

    // Check remote song entry
    assert!(export.contains("#EXTINF:240,Remote Song"));
    assert!(export.contains("https://example.com/stream.mp3"));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_playlist_ops_edge_cases() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    let playlist_id = db
        .create_playlist(Playlist {
            playlist_name: "Ops PL".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    // add_to_playlist with None song field
    let empty_song = Song {
        song: None,
        ..Default::default()
    };
    db.add_to_playlist(&playlist_id, &[empty_song])
        .await
        .unwrap();

    // add_to_playlist duplicate songs
    let song = create_test_song("Song", "/path.mp3");
    let inserted = db.insert_songs(vec![song]).await.unwrap();
    let song_id = inserted[0].song.clone().unwrap().id.unwrap();

    db.add_to_playlist(&playlist_id, &inserted).await.unwrap();
    db.add_to_playlist(&playlist_id, &inserted).await.unwrap();

    assert!(
        db.is_song_in_playlist(&playlist_id, &song_id)
            .await
            .unwrap()
    );

    // remove_from_playlist for song not in playlist
    db.remove_from_playlist(&playlist_id, &["non_existent_song"])
        .await
        .unwrap();

    // remove_playlist
    db.remove_playlist(&playlist_id).await.unwrap();
    assert!(
        !db.is_song_in_playlist(&playlist_id, &song_id)
            .await
            .unwrap()
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_update_song_without_id_is_noop() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    let song_no_id = InnerSong {
        title: Some("No ID".to_string()),
        ..Default::default()
    };
    assert!(db.update_song(&song_no_id).await.is_ok());
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_update_playlist_name() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    let playlist_id = db
        .create_playlist(Playlist {
            playlist_name: "Initial PL".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    db.update_playlist(Playlist {
        playlist_id: Some(playlist_id.clone()),
        playlist_name: "Updated PL".to_string(),
        ..Default::default()
    })
    .await
    .unwrap();

    let entity_res = db
        .get_playlists(
            Playlist {
                playlist_id: Some(playlist_id),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap();
    let playlists_list = entity_res;
    assert_eq!(&playlists_list[0].playlist_name, "Updated PL");
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_update_songs_cascades_album_and_artist() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    let song = Song {
        song: Some(InnerSong {
            title: Some("Initial Song".to_string()),
            path: Some("/song.mp3".to_string()),
            ..Default::default()
        }),
        album: Some(Album {
            album_name: Some("Initial Album".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Initial Artist".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let inserted = db.insert_songs(vec![song]).await.unwrap();
    let song_id = inserted[0].song.as_ref().unwrap().id.clone().unwrap();
    let album_id = inserted[0]
        .album
        .as_ref()
        .unwrap()
        .album_id
        .clone()
        .unwrap();
    let artist_id = inserted[0].artists[0].artist_id.clone().unwrap();

    let mut updated_song = inserted[0].clone();
    updated_song.song.as_mut().unwrap().title = Some("Updated Title".to_string());
    updated_song.album.as_mut().unwrap().album_name = Some("Updated Album".to_string());
    updated_song.artists[0].artist_name = Some("Updated Artist".to_string());

    db.update_songs(vec![updated_song]).await.unwrap();

    let fetched_songs = db
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong {
                id: Some(song_id),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        fetched_songs[0]
            .song
            .as_ref()
            .unwrap()
            .title
            .as_ref()
            .unwrap(),
        "Updated Title"
    );

    let fetched_albums = db
        .get_albums(
            Album {
                album_id: Some(album_id),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap();
    let albums_list = fetched_albums;
    assert_eq!(
        albums_list[0].album_name.as_deref().unwrap(),
        "Updated Album"
    );

    let fetched_artists = db
        .get_artists(
            Artist {
                artist_id: Some(artist_id),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap();
    let artists_list = fetched_artists;
    assert_eq!(
        artists_list[0].artist_name.as_deref().unwrap(),
        "Updated Artist"
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_get_lyrics_success() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;
    let mut song = create_test_song("Lyric Song", "/path/to/lyrics.mp3");
    song.song.as_mut().unwrap().lyrics = Some(Lyrics {
        lines: vec![
            LyricLine {
                text: "Song lyrics line 1".to_string(),
                time_ms: 1000,
            },
            LyricLine {
                text: "Song lyrics line 2".to_string(),
                time_ms: 2000,
            },
        ],
        is_synced: true,
        ..Default::default()
    });
    let inserted = db.insert_songs(vec![song]).await.unwrap();
    let song_id = inserted[0].song.as_ref().unwrap().id.clone().unwrap();

    let lyrics = db.get_lyrics(&song_id).await;

    assert_ok!(lyrics.as_ref());
    let lyrics_val = lyrics.unwrap().unwrap();
    assert!(lyrics_val.is_synced);
    assert_eq!(lyrics_val.lines.len(), 2);
    assert_eq!(lyrics_val.lines[0].text, "Song lyrics line 1");
    assert_eq!(lyrics_val.lines[0].time_ms, 1000);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_get_lyrics_not_found() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    let lyrics = db.get_lyrics("non_existent_song_id").await;

    assert_ok!(lyrics.as_ref());
    assert_eq!(lyrics.unwrap(), None);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_get_entity_songs_and_create_playlist_with_songs() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    let song1 = create_test_song("Entity Song 1", "/path/1.mp3");
    let song2 = create_test_song("Entity Song 2", "/path/2.mp3");
    let inserted = db.insert_songs(vec![song1, song2]).await.unwrap();

    let album_id = inserted[0]
        .album
        .as_ref()
        .unwrap()
        .album_id
        .clone()
        .unwrap();
    let artist_id = inserted[0].artists[0].artist_id.clone().unwrap();
    let genre_id = inserted[0].genre[0].genre_id.clone().unwrap();

    // get_album_songs
    let album_songs = db.get_album_songs(&album_id).await.unwrap();
    assert_len_eq_x!(&album_songs, 2);

    // get_artist_songs
    let artist_songs = db.get_artist_songs(&artist_id).await.unwrap();
    assert_len_eq_x!(&artist_songs, 2);

    // get_genre_songs
    let genre_songs = db.get_genre_songs(&genre_id).await.unwrap();
    assert_len_eq_x!(&genre_songs, 2);

    // create_playlist_with_songs
    let pl = Playlist {
        playlist_name: "Combined PL".to_string(),
        ..Default::default()
    };
    db.create_playlist_with_songs(pl.clone(), &inserted)
        .await
        .unwrap();

    let pl_songs = db
        .get_songs_by_options(GetSongOptions {
            playlist: Some(pl),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_len_eq_x!(&pl_songs, 2);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_empty_inputs_database() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    let inserted = db.insert_songs(vec![]).await.unwrap();
    assert!(inserted.is_empty());

    assert!(db.update_songs(vec![]).await.is_ok());
    assert!(db.remove_songs::<&str>(&[]).await.is_ok());
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_special_characters_search() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    let special_song = create_test_song(
        "Rock & Roll (100%) [AC/DC] 'Special' \"Quotes\" 🎵",
        "/path/special.mp3",
    );
    db.insert_songs(vec![special_song]).await.unwrap();

    let fetched = db
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong {
                title: Some("%AC/DC%".to_string()),
                ..Default::default()
            }),
            inclusive: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_len_eq_x!(&fetched, 1);
    assert!(
        fetched[0]
            .song
            .as_ref()
            .unwrap()
            .title
            .as_ref()
            .unwrap()
            .contains("AC/DC")
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_get_entity_by_options() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    // Empty DB returns empty albums
    let null_res = db.get_albums(Album::default(), false).await.unwrap();
    assert!(null_res.is_empty());

    // Insert data
    let song = Song {
        song: Some(InnerSong {
            title: Some("Song".to_string()),
            path: Some("/path.mp3".to_string()),
            ..Default::default()
        }),
        album: Some(Album {
            album_name: Some("UniqueAlbumName".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("UniqueArtistName".to_string()),
            ..Default::default()
        }],
        genre: vec![Genre {
            genre_name: Some("UniqueGenreName".to_string()),
            ..Default::default()
        }],
    };
    db.insert_songs(vec![song]).await.unwrap();

    // Query Album (exact vs partial)
    let alb_opt_exact = Album {
        album_name: Some("UniqueAlbumName".to_string()),
        ..Default::default()
    };
    let alb_res_exact = db.get_albums(alb_opt_exact, false).await.unwrap();
    let alb_exact = alb_res_exact;
    assert_len_eq_x!(&alb_exact, 1);

    let alb_opt_partial = Album {
        album_name: Some("%Unique%".to_string()),
        ..Default::default()
    };
    let alb_res_partial = db.get_albums(alb_opt_partial, true).await.unwrap();
    let alb_partial = alb_res_partial;
    assert_len_eq_x!(&alb_partial, 1);

    // Query Artist
    let art_opt = Artist {
        artist_name: Some("UniqueArtistName".to_string()),
        ..Default::default()
    };
    let art_res = db.get_artists(art_opt, false).await.unwrap();
    let art_list = art_res;
    assert_len_eq_x!(&art_list, 1);

    // Query Genre
    let gen_opt = Genre {
        genre_name: Some("UniqueGenreName".to_string()),
        ..Default::default()
    };
    let gen_res = db.get_genres(gen_opt, false).await.unwrap();
    let gen_list = gen_res;
    assert_len_eq_x!(&gen_list, 1);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_analytics_edge_cases() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    let song = create_test_song("Song", "/path.mp3");
    let inserted = db.insert_songs(vec![song]).await.unwrap();
    let song_id = inserted[0].song.as_ref().unwrap().id.clone().unwrap();

    db.record_playback_session(PlaybackSessionRecord {
        song: &inserted[0],
        started_at: 1000,
        listened_seconds: 50.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Manual,
        session_id: Some(1),
        replayed: false,
    })
    .await
    .unwrap();

    let analytics1 = db
        .get_song_analytics(AnalyticsQueryOptions::default())
        .await
        .unwrap();
    assert_len_eq_x!(&analytics1.songs, 1);
    assert_eq!(analytics1.songs[0].song_id, song_id);
    assert_eq!(analytics1.songs[0].play_time, 50.0);

    let song2 = create_test_song("Song 2", "/path2.mp3");
    let inserted2 = db.insert_songs(vec![song2]).await.unwrap();

    db.record_playback_session(PlaybackSessionRecord {
        song: &inserted2[0],
        started_at: 2000,
        listened_seconds: 120.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Manual,
        session_id: Some(1),
        replayed: false,
    })
    .await
    .unwrap();

    let analytics2 = db
        .get_song_analytics(AnalyticsQueryOptions::default())
        .await
        .unwrap();
    assert_len_eq_x!(&analytics2.songs, 2);
    assert_eq!(analytics2.songs[0].play_time, 120.0);
    assert_eq!(analytics2.total_listen_time, 170.0);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_get_songs_by_entities() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    // Insert songs with album, artist, genre
    let song = Song {
        song: Some(InnerSong {
            title: Some("Song Entity".to_string()),
            path: Some("/entity/track.mp3".to_string()),
            ..Default::default()
        }),
        album: Some(Album {
            album_name: Some("Target Album".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Target Artist".to_string()),
            ..Default::default()
        }],
        genre: vec![Genre {
            genre_name: Some("Target Genre".to_string()),
            ..Default::default()
        }],
    };

    let inserted = db.insert_songs(vec![song]).await.unwrap();
    let song_id = inserted[0].song.as_ref().unwrap().id.clone().unwrap();

    let songs_by_album = db
        .get_songs_by_options(GetSongOptions {
            album: Some(Album {
                album_name: Some("Target Album".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_len_eq_x!(&songs_by_album, 1);
    assert_eq!(
        songs_by_album[0]
            .song
            .as_ref()
            .unwrap()
            .id
            .as_ref()
            .unwrap(),
        &song_id
    );

    let songs_by_artist = db
        .get_songs_by_options(GetSongOptions {
            artist: Some(Artist {
                artist_name: Some("Target Artist".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_len_eq_x!(&songs_by_artist, 1);
    assert_eq!(
        songs_by_artist[0]
            .song
            .as_ref()
            .unwrap()
            .id
            .as_ref()
            .unwrap(),
        &song_id
    );

    let songs_by_genre = db
        .get_songs_by_options(GetSongOptions {
            genre: Some(Genre {
                genre_name: Some("Target Genre".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_len_eq_x!(&songs_by_genre, 1);
    assert_eq!(
        songs_by_genre[0]
            .song
            .as_ref()
            .unwrap()
            .id
            .as_ref()
            .unwrap(),
        &song_id
    );

    let playlist_id = db
        .create_playlist(Playlist {
            playlist_name: "Bridge PL".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    db.add_to_playlist_bridge(playlist_id.clone(), song_id.clone())
        .await
        .unwrap();
    assert!(
        db.is_song_in_playlist(&playlist_id, &song_id)
            .await
            .unwrap()
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_remove_songs_outside_directories() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    // Insert 1 song inside the directory we will scan
    let song_inside = create_test_song("Inside", "/music/folders/pop/song1.mp3");
    // Insert 1 song outside the directory we will scan
    let song_outside = create_test_song("Outside", "/downloads/song2.mp3");
    // Insert 1 song with no path (e.g. YouTube stream)
    let mut song_no_path = create_test_song("Stream", "");
    if let Some(ref mut inner) = song_no_path.song {
        inner.path = None;
        inner.playback_url = Some(songs_proto::moosync::types::PlaybackUrl {
            url: "https://youtube.com/watch?v=123".to_string(),
            ..Default::default()
        });
    }

    db.insert_songs(vec![song_inside, song_outside, song_no_path])
        .await
        .unwrap();

    // Verify all 3 songs are initially inserted
    let query_options = GetSongOptions {
        song: Some(SearchableSong::default()),
        ..Default::default()
    };
    let songs = db
        .get_songs_by_options(query_options.clone())
        .await
        .unwrap();
    assert_len_eq_x!(&songs, 3);

    // Call remove_songs_outside_directories with /music/folders as scan_dir
    let scan_dirs = vec![PathBuf::from("/music/folders")];
    db.remove_songs_outside_directories(&scan_dirs)
        .await
        .unwrap();

    let remaining = db.get_songs_by_options(query_options).await.unwrap();
    assert_len_eq_x!(&remaining, 2);

    let titles: Vec<String> = remaining
        .iter()
        .map(|s| s.song.as_ref().unwrap().title.clone().unwrap())
        .collect();

    assert!(titles.contains(&"Inside".to_string()));
    assert!(titles.contains(&"Stream".to_string()));
    assert!(!titles.contains(&"Outside".to_string()));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_get_entities_by_mbid_and_id() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    let mut song = create_test_song("MBID Song", "/music/mbid.mp3");
    song.artists = vec![Artist {
        artist_name: Some("MBID Artist".to_string()),
        artist_mbid: Some("mbid-12345".to_string()),
        ..Default::default()
    }];
    song.genre = vec![Genre {
        genre_name: Some("MBID Genre".to_string()),
        ..Default::default()
    }];
    let inserted = db.insert_songs(vec![song]).await.unwrap();
    assert_len_eq_x!(&inserted, 1);

    let artists_by_mbid = db
        .get_artists(
            Artist {
                artist_mbid: Some("mbid-12345".to_string()),
                ..Default::default()
            },
            true,
        )
        .await
        .unwrap();
    assert_len_eq_x!(&artists_by_mbid, 1);
    assert_eq!(
        artists_by_mbid[0].artist_name.as_deref(),
        Some("MBID Artist")
    );

    let all_genres = db.get_genres(Genre::default(), true).await.unwrap();
    assert!(!all_genres.is_empty());
    let genre_id = all_genres[0].genre_id.clone().unwrap();

    let genres_by_id = db
        .get_genres(
            Genre {
                genre_id: Some(genre_id.clone()),
                ..Default::default()
            },
            true,
        )
        .await
        .unwrap();
    assert_len_eq_x!(&genres_by_id, 1);
    assert_eq!(genres_by_id[0].genre_id.as_ref(), Some(&genre_id));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_on_songs_added_emitted_on_insert() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;
    let emitted = Arc::new(Mutex::new(Vec::new()));
    let emitted_clone = emitted.clone();
    db.on_songs_added.listen(move |songs| {
        emitted_clone.lock().unwrap().extend(songs);
    });
    let song = create_test_song("Notified Song", "/notified.mp3");

    let inserted = db.insert_songs(vec![song]).await.unwrap();

    assert_len_eq_x!(&inserted, 1);
    let captured = emitted.lock().unwrap();
    assert_len_eq_x!(&*captured, 1);
    assert_eq!(
        captured[0].song.as_ref().and_then(|s| s.title.as_deref()),
        Some("Notified Song")
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_on_entity_updated_emitted() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;
    let updated_songs = Arc::new(Mutex::new(Vec::new()));
    let updated_songs_clone = updated_songs.clone();
    db.on_song_updated.listen(move |song| {
        updated_songs_clone.lock().unwrap().push(song);
    });
    let updated_albums = Arc::new(Mutex::new(Vec::new()));
    let updated_albums_clone = updated_albums.clone();
    db.on_album_updated.listen(move |album| {
        updated_albums_clone.lock().unwrap().push(album);
    });
    let updated_artists = Arc::new(Mutex::new(Vec::new()));
    let updated_artists_clone = updated_artists.clone();
    db.on_artist_updated.listen(move |artist| {
        updated_artists_clone.lock().unwrap().push(artist);
    });
    let updated_playlists = Arc::new(Mutex::new(Vec::new()));
    let updated_playlists_clone = updated_playlists.clone();
    db.on_playlist_updated.listen(move |playlist| {
        updated_playlists_clone.lock().unwrap().push(playlist);
    });

    let mut song = create_test_song("Original Song", "/original.mp3");
    song.album = Some(Album {
        album_name: Some("Album A".to_string()),
        ..Default::default()
    });
    song.artists = vec![Artist {
        artist_name: Some("Artist A".to_string()),
        ..Default::default()
    }];
    let inserted = db.insert_songs(vec![song]).await.unwrap();
    let song_id = inserted[0].song.as_ref().unwrap().id.clone().unwrap();
    let mut album = inserted[0].album.clone().unwrap();
    album.album_coverpath_high = Some("/album_high.webp".to_string());
    let mut artist = inserted[0].artists[0].clone();
    artist.artist_coverpath = Some("/artist.webp".to_string());
    let playlist_id = db
        .create_playlist(Playlist {
            playlist_name: "Playlist A".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    db.update_song_cover(&song_id, Some("/song_high.webp"), Some("/song_low.webp"))
        .await
        .unwrap();
    db.update_album(album).await.unwrap();
    db.update_artist(artist).await.unwrap();
    db.update_playlist(Playlist {
        playlist_id: Some(playlist_id),
        playlist_name: "Playlist A Renamed".to_string(),
        ..Default::default()
    })
    .await
    .unwrap();

    let songs_captured = updated_songs.lock().unwrap();
    assert_len_eq_x!(&*songs_captured, 1);
    assert_eq!(
        songs_captured[0]
            .song
            .as_ref()
            .and_then(|s| s.song_cover_path_high.as_deref()),
        Some("/song_high.webp")
    );
    let albums_captured = updated_albums.lock().unwrap();
    assert_len_eq_x!(&*albums_captured, 1);
    assert_eq!(
        albums_captured[0].album_coverpath_high.as_deref(),
        Some("/album_high.webp")
    );
    let artists_captured = updated_artists.lock().unwrap();
    assert_len_eq_x!(&*artists_captured, 1);
    assert_eq!(
        artists_captured[0].artist_coverpath.as_deref(),
        Some("/artist.webp")
    );
    let playlists_captured = updated_playlists.lock().unwrap();
    assert_len_eq_x!(&*playlists_captured, 1);
    assert_eq!(playlists_captured[0].playlist_name, "Playlist A Renamed");
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_reinsert_existing_song_overwrites_bridges() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    let mut song1 = create_test_song("Song 1", "/music/song1.mp3");
    song1.album = Some(Album {
        album_name: Some("Old Album".to_string()),
        ..Default::default()
    });
    song1.artists = vec![Artist {
        artist_name: Some("Old Artist A; Old Artist B".to_string()),
        ..Default::default()
    }];
    song1.genre = vec![Genre {
        genre_name: Some("Old Genre".to_string()),
        ..Default::default()
    }];

    let mut other_song = create_test_song("Other Song", "/music/other.mp3");
    other_song.artists = vec![Artist {
        artist_name: Some("Unrelated Artist".to_string()),
        ..Default::default()
    }];

    assert_ok!(db.insert_songs(vec![song1, other_song]).await);

    let mut rescanned_song1 = create_test_song("Song 1", "/music/song1.mp3");
    rescanned_song1.album = Some(Album {
        album_name: Some("New Album".to_string()),
        ..Default::default()
    });
    rescanned_song1.artists = vec![
        Artist {
            artist_name: Some("Old Artist A".to_string()),
            ..Default::default()
        },
        Artist {
            artist_name: Some("Old Artist B".to_string()),
            ..Default::default()
        },
    ];
    rescanned_song1.genre = vec![Genre {
        genre_name: Some("New Genre".to_string()),
        ..Default::default()
    }];

    assert_ok!(db.insert_songs(vec![rescanned_song1]).await);

    let fetched = db
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong {
                path: Some("/music/song1.mp3".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_len_eq_x!(&fetched, 1);
    let mut artist_names: Vec<_> = fetched[0]
        .artists
        .iter()
        .filter_map(|a| a.artist_name.as_deref())
        .collect();
    artist_names.sort();
    assert_eq!(artist_names, vec!["Old Artist A", "Old Artist B"]);
    assert_eq!(
        fetched[0]
            .album
            .as_ref()
            .and_then(|a| a.album_name.as_deref()),
        Some("New Album")
    );
    assert_eq!(
        fetched[0]
            .genre
            .iter()
            .filter_map(|g| g.genre_name.as_deref())
            .collect::<Vec<_>>(),
        vec!["New Genre"]
    );

    let artists_list = db.get_artists(Artist::default(), false).await.unwrap();
    let all_artist_names: Vec<_> = artists_list
        .iter()
        .filter_map(|a| a.artist_name.as_deref())
        .collect();
    assert!(!all_artist_names.contains(&"Old Artist A; Old Artist B"));
    assert!(all_artist_names.contains(&"Unrelated Artist"));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_remote_song_lyrics_with_offset_and_no_song_updated() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    let updated_count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let updated_count_clone = updated_count.clone();
    let _handle = db.on_song_updated.listen(move |_| {
        updated_count_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });

    let lyrics = Lyrics {
        lines: vec![LyricLine {
            text: "Hello remote world".to_string(),
            time_ms: 1500,
        }],
        is_synced: true,
        offset: Some(songs_proto::duration_proto::google::protobuf::Duration {
            seconds: -1,
            nanos: -500_000_000,
        }),
    };

    db.update_lyrics("remote-song-not-in-allsongs", &lyrics)
        .await
        .unwrap();

    let fetched = db
        .get_lyrics("remote-song-not-in-allsongs")
        .await
        .unwrap()
        .expect("lyrics should be stored for remote song");
    assert_eq!(fetched.lines.len(), 1);
    assert_eq!(fetched.lines[0].text, "Hello remote world");
    assert_eq!(
        fetched.offset,
        Some(songs_proto::duration_proto::google::protobuf::Duration {
            seconds: -1,
            nanos: -500_000_000,
        })
    );
    assert_eq!(updated_count.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_analytics_v2_record_and_paged_queries() {
    let db_context = db_context().await;
    let TestDbContext { db, .. } = db_context;

    let remote_song_1 = Song {
        song: Some(InnerSong {
            id: Some("remote-1".to_string()),
            title: Some("Remote Track 1".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_id: Some("art-1".to_string()),
            artist_name: Some("Artist One".to_string()),
            ..Default::default()
        }],
        genre: vec![Genre {
            genre_id: Some("gen-1".to_string()),
            genre_name: Some("Electronic".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };

    let remote_song_2 = Song {
        song: Some(InnerSong {
            id: Some("remote-2".to_string()),
            title: Some("Remote Track 2".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_id: Some("art-2".to_string()),
            artist_name: Some("Artist Two".to_string()),
            ..Default::default()
        }],
        genre: vec![Genre {
            genre_id: Some("gen-2".to_string()),
            genre_name: Some("Ambient".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };

    db.record_playback_session(PlaybackSessionRecord {
        song: &remote_song_1,
        started_at: 1000,
        listened_seconds: 120.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Manual,
        session_id: Some(1),
        replayed: false,
    })
    .await
    .unwrap();
    db.record_playback_session(PlaybackSessionRecord {
        song: &remote_song_1,
        started_at: 2000,
        listened_seconds: 10.0,
        completed: false,
        skipped: true,
        source: PlaybackSource::Queue,
        session_id: Some(1),
        replayed: false,
    })
    .await
    .unwrap();
    db.record_playback_session(PlaybackSessionRecord {
        song: &remote_song_2,
        started_at: 3000,
        listened_seconds: 60.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Explore,
        session_id: Some(2),
        replayed: true,
    })
    .await
    .unwrap();

    let page1 = db
        .get_song_analytics(songs_proto::moosync::types::AnalyticsQueryOptions {
            limit: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(page1.total_count, 2);
    assert_eq!(page1.total_listen_time, 190.0);
    assert_eq!(page1.songs.len(), 1);
    assert_eq!(page1.songs[0].song_id, "remote-1");
    assert_eq!(page1.songs[0].play_count, 2);
    assert_eq!(page1.songs[0].skip_count, 1);
    assert_eq!(page1.songs[0].complete_count, 1);
    assert_eq!(
        page1.songs[0]
            .song
            .as_ref()
            .unwrap()
            .song
            .as_ref()
            .unwrap()
            .title
            .as_deref(),
        Some("Remote Track 1")
    );
    assert_eq!(page1.next_page_token.as_deref(), Some("1"));

    let page2 = db
        .get_song_analytics(songs_proto::moosync::types::AnalyticsQueryOptions {
            limit: Some(1),
            page_token: page1.next_page_token,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(page2.songs.len(), 1);
    assert_eq!(page2.songs[0].song_id, "remote-2");
    assert!(page2.next_page_token.is_none());

    let windowed = db
        .get_song_analytics(songs_proto::moosync::types::AnalyticsQueryOptions {
            since_timestamp: Some(2500),
            until_timestamp: Some(3500),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(windowed.total_count, 1);
    assert_eq!(windowed.total_listen_time, 60.0);
    assert_eq!(windowed.songs[0].song_id, "remote-2");

    let artists = db
        .get_top_artists(songs_proto::moosync::types::AnalyticsQueryOptions {
            limit: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(artists.total_count, 2);
    assert_eq!(artists.artists[0].artist_name, "Artist One");
    assert_eq!(artists.next_page_token.as_deref(), Some("1"));

    let genres = db
        .get_top_genres(songs_proto::moosync::types::AnalyticsQueryOptions {
            limit: Some(10),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(genres.total_count, 2);
    assert_eq!(genres.genres[0].genre_name, "Electronic");

    let history = db
        .get_listening_history(songs_proto::moosync::types::AnalyticsQueryOptions {
            since_timestamp: Some(1500),
            limit: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(history.total_count, 2);
    assert_eq!(history.entries[0].song_id, "remote-2");
    assert!(history.entries[0].completed);
    assert!(history.entries[0].song.is_some());
    assert_eq!(history.next_page_token.as_deref(), Some("1"));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_remove_songs_not_in_paths_removes_missing_and_preserves_present_and_remote() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let present_fs = create_test_song("Present FS", "/storage/emulated/0/Music/present.mp3");
    let deleted_fs = create_test_song("Deleted FS", "/storage/emulated/0/Music/deleted.mp3");
    let present_content = create_test_song(
        "Present Content",
        "content://com.android.externalstorage.documents/tree/primary%3AMusic/document/a.mp3",
    );
    let deleted_content = create_test_song(
        "Deleted Content",
        "content://com.android.externalstorage.documents/tree/primary%3AMusic/document/b.mp3",
    );
    let mut remote = create_test_song("Remote", "");
    if let Some(ref mut inner) = remote.song {
        inner.path = None;
        inner.playback_url = Some(PlaybackUrl {
            url: "https://example.com/stream.mp3".to_string(),
            ..Default::default()
        });
    }
    let inserted = db
        .insert_songs(vec![
            present_fs,
            deleted_fs,
            present_content,
            deleted_content,
            remote,
        ])
        .await
        .unwrap();
    let deleted_ids: HashSet<String> = inserted
        .iter()
        .filter_map(|s| {
            let inner = s.song.as_ref()?;
            let title = inner.title.as_deref()?;
            if title == "Deleted FS" || title == "Deleted Content" {
                inner.id.clone()
            } else {
                None
            }
        })
        .collect();
    let removed_events = Arc::new(Mutex::new(Vec::new()));
    let removed_events_clone = Arc::clone(&removed_events);
    db.on_songs_removed.listen(move |ids| {
        removed_events_clone.lock().unwrap().extend(ids);
    });
    let scanned_paths = HashSet::from([
        "/storage/emulated/0/Music/present.mp3".to_string(),
        "content://com.android.externalstorage.documents/tree/primary%3AMusic/document/a.mp3"
            .to_string(),
    ]);

    let result = db.remove_songs_not_in_paths(&scanned_paths).await;

    assert_ok!(result);
    let remaining = db
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong::default()),
            ..Default::default()
        })
        .await
        .unwrap();
    let titles: HashSet<String> = remaining
        .iter()
        .filter_map(|s| s.song.as_ref()?.title.clone())
        .collect();
    assert_eq!(remaining.len(), 3);
    assert!(titles.contains("Present FS"));
    assert!(titles.contains("Present Content"));
    assert!(titles.contains("Remote"));
    assert!(!titles.contains("Deleted FS"));
    assert!(!titles.contains("Deleted Content"));
    let emitted_set: HashSet<String> = removed_events.lock().unwrap().iter().cloned().collect();
    assert_eq!(emitted_set, deleted_ids);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_remove_songs_not_in_paths_empty_set_removes_all_local_preserves_remote() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let local_fs = create_test_song("Local FS", "/music/local.mp3");
    let local_content = create_test_song("Local Content", "content://tree/doc/local.mp3");
    let mut remote = create_test_song("Remote", "");
    if let Some(ref mut inner) = remote.song {
        inner.path = None;
        inner.playback_url = Some(PlaybackUrl {
            url: "https://example.com/live.ogg".to_string(),
            ..Default::default()
        });
    }
    db.insert_songs(vec![local_fs, local_content, remote])
        .await
        .unwrap();
    let empty_paths = HashSet::new();

    let result = db.remove_songs_not_in_paths(&empty_paths).await;

    assert_ok!(result);
    let remaining = db
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong::default()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(
        remaining[0].song.as_ref().and_then(|s| s.title.as_deref()),
        Some("Remote")
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_on_songs_removed_emitted_on_remove_songs() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let song = create_test_song("Removable", "/music/removable.mp3");
    let inserted = db.insert_songs(vec![song]).await.unwrap();
    let song_id = inserted[0].song.as_ref().unwrap().id.clone().unwrap();
    let events = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
    let events_clone = Arc::clone(&events);
    db.on_songs_removed.listen(move |ids| {
        events_clone.lock().unwrap().push(ids);
    });

    db.remove_songs::<&str>(&[]).await.unwrap();
    db.remove_songs(&[song_id.as_str()]).await.unwrap();

    let captured = events.lock().unwrap();
    assert_eq!(captured.len(), 1);
    assert_eq!(captured[0], vec![song_id]);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_on_songs_removed_emitted_on_remove_songs_outside_directories() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let inside = create_test_song("Inside", "/music/keep/a.mp3");
    let outside = create_test_song("Outside", "/downloads/drop/b.mp3");
    let inserted = db.insert_songs(vec![inside, outside]).await.unwrap();
    let outside_id = inserted
        .iter()
        .find_map(|s| {
            let inner = s.song.as_ref()?;
            (inner.title.as_deref() == Some("Outside")).then(|| inner.id.clone())
        })
        .flatten()
        .unwrap();
    let events = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
    let events_clone = Arc::clone(&events);
    db.on_songs_removed.listen(move |ids| {
        events_clone.lock().unwrap().push(ids);
    });

    let result = db
        .remove_songs_outside_directories(&[PathBuf::from("/music/keep")])
        .await;

    assert_ok!(result);
    let captured = events.lock().unwrap();
    assert_eq!(captured.len(), 1);
    assert_eq!(captured[0], vec![outside_id]);
}

#[tracing::instrument(level = "debug", skip_all)]
fn make_remote_song(
    id: &str,
    title: &str,
    artist_id: &str,
    artist_name: &str,
    genre_name: &str,
    extension: &str,
) -> Song {
    Song {
        song: Some(InnerSong {
            id: Some(id.to_string()),
            title: Some(title.to_string()),
            r#type: SongType::Url.into(),
            url: Some(format!("https://example.com/{id}")),
            extension: Some(extension.to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_id: Some(artist_id.to_string()),
            artist_name: Some(artist_name.to_string()),
            extension: Some(extension.to_string()),
            ..Default::default()
        }],
        genre: vec![Genre {
            genre_id: Some(format!("{extension}:{genre_name}")),
            genre_name: Some(genre_name.to_string()),
            ..Default::default()
        }],
        ..Default::default()
    }
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_short_completed_track_counts_as_play_in_all_time_and_windowed() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let short_song = make_remote_song("ext:short", "Interlude", "ext:a1", "Artist", "Pop", "ext");

    db.record_playback_session(PlaybackSessionRecord {
        song: &short_song,
        started_at: 5000,
        listened_seconds: 3.5,
        completed: true,
        skipped: false,
        source: PlaybackSource::Album,
        session_id: Some(10),
        replayed: false,
    })
    .await
    .unwrap();

    let all_time = db
        .get_song_analytics(AnalyticsQueryOptions::default())
        .await
        .unwrap();
    let windowed = db
        .get_song_analytics(AnalyticsQueryOptions {
            since_timestamp: Some(4000),
            until_timestamp: Some(6000),
            ..Default::default()
        })
        .await
        .unwrap();

    assert_eq!(all_time.songs[0].play_count, 1);
    assert_eq!(all_time.songs[0].complete_count, 1);
    assert_eq!(all_time.songs[0].last_played_at, Some(5000));
    assert_eq!(windowed.songs[0].play_count, 1);
    assert_eq!(windowed.songs[0].complete_count, 1);
    assert_eq!(windowed.songs[0].last_played_at, Some(5000));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_affinity_sorting_and_filters_on_song_analytics() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let high_affinity = make_remote_song("sp:high", "Love It", "sp:a1", "Band", "Rock", "spotify");
    let dismissed = make_remote_song("sp:bad", "Nope", "sp:a2", "Other", "Rock", "spotify");
    let yt_song = make_remote_song("yt:1", "YT Song", "yt:a1", "Band", "Rock", "ytmusic");

    db.record_playback_session(PlaybackSessionRecord {
        song: &high_affinity,
        started_at: now - 60,
        listened_seconds: 180.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Explore,
        session_id: Some(1),
        replayed: true,
    })
    .await
    .unwrap();
    db.record_playlist_add(&high_affinity, now - 30)
        .await
        .unwrap();
    db.set_song_feedback(&high_affinity, 1, now - 20)
        .await
        .unwrap();

    db.record_playback_session(PlaybackSessionRecord {
        song: &dismissed,
        started_at: now - 50,
        listened_seconds: 200.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Manual,
        session_id: Some(1),
        replayed: false,
    })
    .await
    .unwrap();
    db.set_song_feedback(&dismissed, -1, now - 10)
        .await
        .unwrap();

    db.record_playback_session(PlaybackSessionRecord {
        song: &yt_song,
        started_at: now - 40,
        listened_seconds: 10.0,
        completed: false,
        skipped: true,
        source: PlaybackSource::Autoplay,
        session_id: Some(2),
        replayed: false,
    })
    .await
    .unwrap();

    let ranked = db
        .get_song_analytics(AnalyticsQueryOptions {
            sort_by: Some(AnalyticsSortBy::Affinity as i32),
            exclude_dismissed: Some(true),
            extension: Some("spotify".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    let explore_only = db
        .get_song_analytics(AnalyticsQueryOptions {
            sources: vec![PlaybackSource::Explore as i32],
            exclude_skipped: Some(true),
            min_completion_rate: Some(0.5),
            ..Default::default()
        })
        .await
        .unwrap();
    let history = db
        .get_listening_history(AnalyticsQueryOptions {
            sources: vec![PlaybackSource::Explore as i32],
            ..Default::default()
        })
        .await
        .unwrap();
    let latest_session = db.get_latest_listening_session().await.unwrap();

    assert_eq!(ranked.total_count, 1);
    assert_eq!(ranked.songs[0].song_id, "sp:high");
    assert_eq!(ranked.songs[0].playlist_add_count, 1);
    assert_eq!(ranked.songs[0].replay_count, 1);
    assert_eq!(ranked.songs[0].feedback, 1);
    assert!(ranked.songs[0].affinity_score > 9.0);
    assert_eq!(explore_only.total_count, 1);
    assert_eq!(explore_only.songs[0].song_id, "sp:high");
    assert_eq!(explore_only.songs[0].playlist_add_count, 1);
    assert_eq!(explore_only.songs[0].replay_count, 1);
    assert_eq!(history.total_count, 1);
    assert_eq!(history.entries[0].source, PlaybackSource::Explore as i32);
    assert_eq!(history.entries[0].session_id, Some(1));
    assert!(history.entries[0].replayed);
    assert_eq!(latest_session, Some((2, now - 40)));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_cross_provider_artist_and_genre_merging_prefers_higher_play_time_or_extension() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let sp_song = make_remote_song(
        "sp:1",
        "Track 1",
        "sp:art1",
        "Daft Punk",
        "Hip-Hop",
        "spotify",
    );
    let yt_song = make_remote_song(
        "yt:1",
        "Track 2",
        "yt:art9",
        "  daft   punk ",
        "hip hop",
        "ytmusic",
    );

    db.record_playback_session(PlaybackSessionRecord {
        song: &sp_song,
        started_at: 1000,
        listened_seconds: 100.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Manual,
        session_id: Some(1),
        replayed: false,
    })
    .await
    .unwrap();
    db.record_playback_session(PlaybackSessionRecord {
        song: &yt_song,
        started_at: 2000,
        listened_seconds: 250.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Manual,
        session_id: Some(1),
        replayed: true,
    })
    .await
    .unwrap();

    let merged_artists = db
        .get_top_artists(AnalyticsQueryOptions::default())
        .await
        .unwrap();
    let merged_genres = db
        .get_top_genres(AnalyticsQueryOptions::default())
        .await
        .unwrap();
    let spotify_artists = db
        .get_top_artists(AnalyticsQueryOptions {
            extension: Some("spotify".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();

    assert_eq!(merged_artists.total_count, 1);
    assert_eq!(merged_artists.artists[0].artist_id, "yt:art9");
    assert_eq!(merged_artists.artists[0].play_time, 350.0);
    assert_eq!(merged_artists.artists[0].replay_count, 1);
    assert_eq!(merged_genres.total_count, 1);
    assert_eq!(merged_genres.genres[0].play_time, 350.0);
    assert_eq!(spotify_artists.total_count, 1);
    assert_eq!(spotify_artists.artists[0].artist_id, "sp:art1");
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_unplayed_feedback_and_suppressed_songs() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let dismissed = make_remote_song(
        "ext:dismissed",
        "Bad Track",
        "ext:a1",
        "Alpha",
        "Pop",
        "ext",
    );
    let chronic_skip = make_remote_song("ext:skip", "Skip Me", "ext:a2", "Beta", "Pop", "ext");
    let recent = make_remote_song("ext:recent", "Just Played", "ext:a3", "Gamma", "Pop", "ext");
    let old = make_remote_song("ext:old", "Old Song", "ext:a4", "Delta", "Pop", "ext");

    db.set_song_feedback(&dismissed, -1, 1000).await.unwrap();
    for ts in [100, 200, 300] {
        db.record_playback_session(PlaybackSessionRecord {
            song: &chronic_skip,
            started_at: ts,
            listened_seconds: 5.0,
            completed: false,
            skipped: true,
            source: PlaybackSource::Autoplay,
            session_id: Some(1),
            replayed: false,
        })
        .await
        .unwrap();
    }
    db.record_playback_session(PlaybackSessionRecord {
        song: &recent,
        started_at: 5000,
        listened_seconds: 120.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Manual,
        session_id: Some(2),
        replayed: false,
    })
    .await
    .unwrap();
    db.record_playback_session(PlaybackSessionRecord {
        song: &old,
        started_at: 100,
        listened_seconds: 120.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Manual,
        session_id: Some(1),
        replayed: false,
    })
    .await
    .unwrap();

    let (ids, keys) = db.get_suppressed_songs(4000).await.unwrap();

    assert_eq!(ids.len(), 3);
    assert_eq!(ids[0], "ext:dismissed");
    assert_eq!(ids[1], "ext:skip");
    assert_eq!(ids[2], "ext:recent");
    assert!(keys.contains(&"bad track|alpha".to_string()));
    assert!(keys.contains(&"skip me|beta".to_string()));
    assert!(keys.contains(&"just played|gamma".to_string()));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_get_rediscover_songs_filters_deleted_files_and_disabled_extensions() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let existing_file = _temp_dir.path().join("present.mp3");
    fs::write(&existing_file, b"audio").unwrap();
    let missing_file = _temp_dir.path().join("deleted.mp3");

    let mut local_ok = create_test_song("Present Local", existing_file.to_str().unwrap());
    local_ok.song.as_mut().unwrap().id = Some("local_present".to_string());
    let mut local_deleted = create_test_song("Deleted Local", missing_file.to_str().unwrap());
    local_deleted.song.as_mut().unwrap().id = Some("local_deleted".to_string());
    let ext_ok = make_remote_song(
        "sp:ok",
        "Old Fav",
        "sp:a1",
        "Fav Artist",
        "Indie",
        "spotify",
    );
    let ext_disabled =
        make_remote_song("yt:off", "Disabled Ext", "yt:a1", "Off", "Indie", "ytmusic");
    let recent_song = make_remote_song("sp:recent", "Recent", "sp:a2", "New", "Indie", "spotify");
    let stale_ts = 1_000_000;
    let cutoff_ts = 2_000_000;

    for song in [&local_ok, &local_deleted, &ext_ok, &ext_disabled] {
        db.record_playback_session(PlaybackSessionRecord {
            song,
            started_at: stale_ts,
            listened_seconds: 180.0,
            completed: true,
            skipped: false,
            source: PlaybackSource::Manual,
            session_id: Some(1),
            replayed: false,
        })
        .await
        .unwrap();
    }
    db.record_playback_session(PlaybackSessionRecord {
        song: &recent_song,
        started_at: cutoff_ts + 500,
        listened_seconds: 180.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Manual,
        session_id: Some(2),
        replayed: false,
    })
    .await
    .unwrap();

    let active_extensions = HashSet::from(["spotify".to_string()]);
    let rediscover = db
        .get_rediscover_songs(cutoff_ts, 20, &active_extensions)
        .await
        .unwrap();

    let titles: HashSet<String> = rediscover
        .iter()
        .filter_map(|s| s.song.as_ref()?.title.clone())
        .collect();
    assert_eq!(rediscover.len(), 2);
    assert!(titles.contains("Present Local"));
    assert!(titles.contains("Old Fav"));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_remote_songs_in_local_playlists_hidden_from_library_and_deduped() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let local_song = create_test_song("Local Song", "/music/local.mp3");
    db.insert_songs(vec![local_song]).await.unwrap();
    let playlist_id = db
        .create_playlist(Playlist {
            playlist_name: "Mixed Playlist".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();
    let remote_song = make_remote_song(
        "ytmusic:abc123",
        "Remote Track",
        "ytmusic:art1",
        "Remote Artist",
        "Synth",
        "ytmusic",
    );

    let first_added = db
        .add_to_playlist(&playlist_id, from_ref(&remote_song))
        .await
        .unwrap();
    let second_added = db
        .add_to_playlist(&playlist_id, from_ref(&remote_song))
        .await
        .unwrap();

    let playlist_songs = db.get_playlist_songs(&playlist_id).await.unwrap();
    let library_songs = db
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong {
                show_in_library: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();

    assert_eq!(first_added.len(), 1);
    assert_eq!(second_added.len(), 0);
    assert_eq!(playlist_songs.len(), 1);
    assert_eq!(
        playlist_songs[0]
            .song
            .as_ref()
            .and_then(|s| s.extension.as_deref()),
        Some("ytmusic")
    );
    assert_eq!(library_songs.len(), 1);
    assert_eq!(
        library_songs[0]
            .song
            .as_ref()
            .and_then(|s| s.title.as_deref()),
        Some("Local Song")
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_backfill_analytics_songs_is_idempotent() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let song = make_remote_song("sp:bf", "Track", "sp:a1", "Artist", "Pop", "spotify");
    db.record_playback_session(PlaybackSessionRecord {
        song: &song,
        started_at: 1000,
        listened_seconds: 60.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Manual,
        session_id: Some(1),
        replayed: false,
    })
    .await
    .unwrap();

    let updated = db.backfill_analytics_songs().await.unwrap();

    assert_eq!(updated, 0);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_rediscover_excludes_uninstalled_extensions_in_sql_before_limit() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let stale_ts = now - 20 * 86_400;

    for idx in 0..60 {
        let ext_song = make_remote_song(
            &format!("uninstalled:track_{idx}"),
            &format!("Dead Ext Track {idx}"),
            &format!("uninstalled:art_{idx}"),
            "Dead Ext Artist",
            "Pop",
            "uninstalled.ext",
        );
        for rep in 0..3 {
            db.record_playback_session(PlaybackSessionRecord {
                song: &ext_song,
                started_at: stale_ts + rep,
                listened_seconds: 180.0,
                completed: true,
                skipped: false,
                source: PlaybackSource::Manual,
                session_id: Some(1),
                replayed: false,
            })
            .await
            .unwrap();
        }
    }

    let local_file = _temp_dir.path().join("rediscover_survivor.mp3");
    fs::write(&local_file, b"audio").unwrap();
    let local_song = Song {
        song: Some(InnerSong {
            id: Some("local_survivor".to_string()),
            title: Some("Local Survivor".to_string()),
            path: Some(local_file.to_string_lossy().into_owned()),
            ..Default::default()
        }),
        ..Default::default()
    };
    db.record_playback_session(PlaybackSessionRecord {
        song: &local_song,
        started_at: stale_ts,
        listened_seconds: 120.0,
        completed: true,
        skipped: false,
        source: PlaybackSource::Manual,
        session_id: Some(2),
        replayed: false,
    })
    .await
    .unwrap();

    let rediscover = db
        .get_rediscover_songs(now - 14 * 86_400, 10, &HashSet::new())
        .await
        .unwrap();

    assert_eq!(rediscover.len(), 1);
    assert_eq!(
        rediscover[0].song.as_ref().and_then(|s| s.id.as_deref()),
        Some("local_survivor")
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_legacy_null_show_in_library_and_analytics_backfill_on_startup() {
    let temp_dir = TempDir::new("moosync_legacy_upgrade").expect("failed to create temp dir");
    let db_dir = temp_dir.path().join("db_dir");
    let db = Database::new(db_dir.clone()).await;
    let legacy_local = Song {
        song: Some(InnerSong {
            id: Some("legacy_local_1".to_string()),
            title: Some("Legacy Local".to_string()),
            path: Some("/music/legacy_local.mp3".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    db.insert_songs(vec![legacy_local.clone()]).await.unwrap();
    let legacy_remote = make_remote_song(
        "spotify:legacy_1",
        "Legacy Remote",
        "spotify:art_1",
        "  The   Strokes ",
        "Rock",
        "spotify",
    );
    let legacy_artistless = Song {
        song: Some(InnerSong {
            id: Some("local_no_artist".to_string()),
            title: Some("Instrumental".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    drop(db);

    let sqlite_file = db_dir.join("songs.db");
    let pool = SqlitePool::connect(&format!("sqlite://{}", sqlite_file.display()))
        .await
        .unwrap();
    sqlx::query("UPDATE allsongs SET show_in_library = NULL WHERE _id = 'legacy_local_1'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO analytics_songs (song_id, song_data, updated_at, extension, primary_artist_norm) \
         VALUES (?1, ?2, 1000, NULL, NULL), (?3, ?4, 1000, NULL, NULL)",
    )
    .bind("spotify:legacy_1")
    .bind(legacy_remote.encode_to_vec())
    .bind("local_no_artist")
    .bind(legacy_artistless.encode_to_vec())
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let reopened = Database::new(db_dir).await;
    let playlist_id = reopened
        .create_playlist(Playlist {
            playlist_name: "Legacy Test Playlist".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();
    reopened
        .add_to_playlist(&playlist_id, from_ref(&legacy_local))
        .await
        .unwrap();
    let visible_songs = reopened
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong {
                show_in_library: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    let second_backfill = reopened.backfill_analytics_songs().await.unwrap();

    let verify_pool = SqlitePool::connect(&format!("sqlite://{}", sqlite_file.display()))
        .await
        .unwrap();
    let backfilled_remote: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT extension, primary_artist_norm FROM analytics_songs WHERE song_id = 'spotify:legacy_1'",
    )
    .fetch_one(&verify_pool)
    .await
    .unwrap();
    let backfilled_artistless: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT extension, primary_artist_norm FROM analytics_songs WHERE song_id = 'local_no_artist'",
    )
    .fetch_one(&verify_pool)
    .await
    .unwrap();

    assert_eq!(visible_songs.len(), 1);
    assert_eq!(second_backfill, 0);
    assert_eq!(
        backfilled_remote,
        (Some("spotify".to_string()), Some("the strokes".to_string()))
    );
    assert_eq!(backfilled_artistless, (None, Some(String::new())));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_top_artists_and_genres_deterministic_tie_break() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let song_b = make_remote_song("s:b", "Track B", "art_b", "Beta Artist", "Rock", "ext_a");
    let song_a = make_remote_song("s:a", "Track A", "art_a", "Alpha Artist", "Jazz", "ext_a");
    for song in [&song_b, &song_a] {
        db.record_playback_session(PlaybackSessionRecord {
            song,
            started_at: 1000,
            listened_seconds: 100.0,
            completed: true,
            skipped: false,
            source: PlaybackSource::Manual,
            session_id: Some(1),
            replayed: false,
        })
        .await
        .unwrap();
    }

    let first_artists = db
        .get_top_artists(AnalyticsQueryOptions::default())
        .await
        .unwrap();
    let second_artists = db
        .get_top_artists(AnalyticsQueryOptions::default())
        .await
        .unwrap();
    let first_genres = db
        .get_top_genres(AnalyticsQueryOptions::default())
        .await
        .unwrap();

    assert_eq!(
        first_artists
            .artists
            .iter()
            .map(|a| a.artist_id.as_str())
            .collect::<Vec<_>>(),
        vec!["art_a", "art_b"]
    );
    assert_eq!(
        second_artists
            .artists
            .iter()
            .map(|a| a.artist_id.as_str())
            .collect::<Vec<_>>(),
        vec!["art_a", "art_b"]
    );
    assert_eq!(
        first_genres
            .genres
            .iter()
            .map(|g| g.genre_name.as_str())
            .collect::<Vec<_>>(),
        vec!["Jazz", "Rock"]
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_create_playlist_with_remote_songs_populates_entities_idempotently() {
    let TestDbContext { _temp_dir, db } = db_context().await;
    let remote_song = Song {
        song: Some(InnerSong {
            id: Some("spotify_free:track:abc123".to_string()),
            title: Some("Remote Track".to_string()),
            r#type: SongType::Url as i32,
            song_cover_path_high: Some("https://img.example/cover.jpg".to_string()),
            song_cover_path_low: Some("https://img.example/cover.jpg".to_string()),
            ..Default::default()
        }),
        album: Some(Album {
            album_name: Some("Remote Album".to_string()),
            album_coverpath_high: Some("https://img.example/cover.jpg".to_string()),
            album_coverpath_low: Some("https://img.example/cover.jpg".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Remote Artist".to_string()),
            artist_coverpath: Some("https://img.example/cover.jpg".to_string()),
            ..Default::default()
        }],
        genre: vec![Genre {
            genre_name: Some("Pop".to_string()),
            ..Default::default()
        }],
    };
    let playlist_one = Playlist {
        playlist_name: "Saved One".to_string(),
        ..Default::default()
    };
    let playlist_two = Playlist {
        playlist_name: "Saved Two".to_string(),
        ..Default::default()
    };

    assert_ok!(
        db.create_playlist_with_songs(playlist_one, std::slice::from_ref(&remote_song))
            .await
    );
    assert_ok!(
        db.create_playlist_with_songs(playlist_two, std::slice::from_ref(&remote_song))
            .await
    );

    let albums = db.get_albums(Album::default(), false).await.unwrap();
    let artists = db.get_artists(Artist::default(), false).await.unwrap();
    let genres = db.get_genres(Genre::default(), false).await.unwrap();
    let songs = db
        .get_songs_by_options(GetSongOptions::default())
        .await
        .unwrap();
    assert_eq!(songs.len(), 1);
    assert_eq!(albums.len(), 1);
    assert_eq!(albums[0].album_name.as_deref(), Some("Remote Album"));
    assert_eq!(artists.len(), 1);
    assert_eq!(artists[0].artist_name.as_deref(), Some("Remote Artist"));
    assert_eq!(genres.len(), 1);
    assert_eq!(genres[0].genre_name.as_deref(), Some("Pop"));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_smart_playlist_config_roundtrip() {
    let context = db_context().await;
    let config = SmartPlaylistConfig {
        mood: "focus".to_string(),
        languages: vec!["en".to_string(), "hi".to_string()],
        genres: vec!["lo-fi".to_string()],
        seed_song_ids: vec!["seed_1".to_string(), "seed_2".to_string()],
        providers: vec!["app.moosync.taste_explorer".to_string()],
    };
    let playlist = Playlist {
        playlist_name: "Focus Smart Mix".to_string(),
        smart_playlist_config: Some(config.clone()),
        ..Default::default()
    };

    let id = context.db.create_playlist(playlist).await.unwrap();
    let fetched = context
        .db
        .get_playlists(
            Playlist {
                playlist_id: Some(id.clone()),
                ..Default::default()
            },
            true,
        )
        .await
        .unwrap();
    let bridge_songs = context.db.get_playlist_songs(&id).await.unwrap();

    assert_eq!(fetched.len(), 1);
    assert_eq!(fetched[0].smart_playlist_config, Some(config));
    assert!(bridge_songs.is_empty());
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_smart_playlist_hidden_seed_songs_excluded_from_all_songs() {
    let context = db_context().await;
    let local_song = create_test_song("Local Track", "/music/local.mp3");
    let inserted_local = context.db.insert_songs(vec![local_song]).await.unwrap();
    let mut remote_seed = Song {
        song: Some(InnerSong {
            id: Some("spotify:track:seed1".to_string()),
            title: Some("Remote Seed".to_string()),
            r#type: SongType::Url as i32,
            extension: Some("app.moosync.spotify".to_string()),
            ..Default::default()
        }),
        artists: vec![Artist {
            artist_name: Some("Seed Artist".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };

    context
        .db
        .ensure_songs_exist_hidden(from_mut(&mut remote_seed))
        .await
        .unwrap();
    let visible_all_songs = context
        .db
        .get_songs_by_options(GetSongOptions {
            song: Some(SearchableSong {
                show_in_library: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    let hydrated = context
        .db
        .get_songs_by_ids(&[
            "spotify:track:seed1".to_string(),
            inserted_local[0].song.as_ref().unwrap().id.clone().unwrap(),
        ])
        .await
        .unwrap();

    assert_eq!(visible_all_songs.len(), 1);
    assert_eq!(
        visible_all_songs[0]
            .song
            .as_ref()
            .and_then(|s| s.title.as_deref()),
        Some("Local Track")
    );
    assert_eq!(hydrated.len(), 2);
    assert_eq!(
        hydrated[0].song.as_ref().and_then(|s| s.id.as_deref()),
        Some("spotify:track:seed1")
    );
    assert_eq!(
        hydrated[0].artists[0].artist_name.as_deref(),
        Some("Seed Artist")
    );
}
