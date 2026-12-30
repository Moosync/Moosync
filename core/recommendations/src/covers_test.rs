use rstest::rstest;
use songs_proto::moosync::types::{Album, InnerSong, Song};
use tracing_test::traced_test;

use crate::covers::backfill_song_entity_covers;

#[rstest]
#[case::missing(None, Some("song.jpg"))]
#[case::blank(Some(" "), Some("song.jpg"))]
#[case::present(Some("album.jpg"), Some("album.jpg"))]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_album_uses_song_cover_unless_it_has_one(
    #[case] album_cover: Option<&str>,
    #[case] expected: Option<&str>,
) {
    let mut song = Song {
        song: Some(InnerSong {
            song_cover_path_high: Some("song.jpg".to_string()),
            ..Default::default()
        }),
        album: Some(Album {
            album_coverpath_high: album_cover.map(str::to_string),
            ..Default::default()
        }),
        ..Default::default()
    };

    backfill_song_entity_covers(&mut song);

    let album = song.album.unwrap();
    assert_eq!(album.album_coverpath_high.as_deref(), expected);
}
