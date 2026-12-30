use assertables::assert_ok;
use database::Database;
use rstest::rstest;
use songs_proto::moosync::types::{InnerSong, Lyrics, Playlist, Song, SongType};
use tempdir::TempDir;
use tracing_test::traced_test;

use crate::library::{LibrarySnapshot, without_lyrics};

#[tracing::instrument(level = "debug", skip_all)]
fn song(id: &str) -> Song {
    Song {
        song: Some(InnerSong {
            id: Some(id.to_string()),
            title: Some(format!("Title {id}")),
            path: Some(format!("/music/{id}.mp3")),
            r#type: SongType::Local as i32,
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn ids(songs: &[Song]) -> Vec<&str> {
    songs
        .iter()
        .filter_map(|song| song.song.as_ref()?.id.as_deref())
        .collect()
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_without_lyrics_only_removes_lyrics() {
    let mut with_lyrics = song("a");
    with_lyrics.song.as_mut().unwrap().lyrics = Some(Lyrics::default());

    let result = without_lyrics(with_lyrics);

    assert_eq!(result, song("a"));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_empty_database_gives_empty_snapshot() {
    let tmp = TempDir::new("recs_library_test").unwrap();
    let db = Database::new(tmp.path().to_path_buf()).await;

    let snapshot = LibrarySnapshot::load(&db).await;

    assert!(snapshot.history.is_empty());
    assert!(snapshot.favorites.is_empty());
    assert!(snapshot.playlist_songs.is_empty());
    assert!(snapshot.songs.is_empty());
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_library_is_limited_to_500_songs() {
    let tmp = TempDir::new("recs_library_test").unwrap();
    let db = Database::new(tmp.path().to_path_buf()).await;
    let songs = (0..510).map(|index| song(&index.to_string())).collect();
    assert_ok!(db.insert_songs(songs).await);

    let snapshot = LibrarySnapshot::load(&db).await;

    assert_eq!(snapshot.songs.len(), 500);
}

#[rstest]
#[case(None, vec!["a", "b"])]
#[case(Some("app.moosync.spotify"), vec![])]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_only_local_playlists_shape_the_taste(
    #[case] extension: Option<&str>,
    #[case] expected: Vec<&str>,
) {
    let tmp = TempDir::new("recs_library_test").unwrap();
    let db = Database::new(tmp.path().to_path_buf()).await;
    for songs in [[song("a"), song("b")], [song("b"), song("a")]] {
        let playlist = Playlist {
            playlist_name: "Saved".to_string(),
            extension: extension.map(str::to_string),
            ..Default::default()
        };
        assert_ok!(db.create_playlist_with_songs(playlist, &songs).await);
    }

    let snapshot = LibrarySnapshot::load(&db).await;

    let mut found = ids(&snapshot.playlist_songs);
    found.sort_unstable();
    assert_eq!(found, expected);
}
