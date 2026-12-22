use std::{
    fs::{self, File},
    io::Write,
    sync::{Arc, Mutex},
};

use assertables::{assert_err, assert_matches, assert_not_empty, assert_ok};
use rstest::{fixture, rstest};
use songs_proto::moosync::types::Playlist;
use tempdir::TempDir;
use tracing_test::traced_test;

use crate::{PlaylistSongId, ScanProgress, ScannerHolder, error::ScannerError};

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
fn temp_dir_fixture() -> TempDir {
    TempDir::new("moosync_holder_test").expect("failed to create temp dir")
}

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
fn default_scanner() -> ScannerHolder { ScannerHolder::new() }

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_scanner_holder_scan_dirs_not_configured(default_scanner: ScannerHolder) {
    let res = default_scanner.start_scan().await;

    assert_err!(res.as_ref());
    assert_matches!(res.unwrap_err(), ScannerError::ScanDirsNotConfigured);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_scanner_holder_thumbnail_dir_not_configured(
    default_scanner: ScannerHolder,
    temp_dir_fixture: TempDir,
) {
    default_scanner.set_scan_dirs(vec![temp_dir_fixture.path().to_path_buf()]);

    let res = default_scanner.start_scan().await;

    assert_err!(res.as_ref());
    assert_matches!(res.unwrap_err(), ScannerError::ThumbnailDirNotConfigured);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_scanner_holder_song_callback_not_configured(
    default_scanner: ScannerHolder,
    temp_dir_fixture: TempDir,
) {
    default_scanner.set_scan_dirs(vec![temp_dir_fixture.path().to_path_buf()]);
    default_scanner.set_thumbnail_dir(temp_dir_fixture.path().to_path_buf());

    let res = default_scanner.start_scan().await;

    assert_err!(res.as_ref());
    assert_matches!(res.unwrap_err(), ScannerError::SongCallbackNotConfigured);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_scanner_holder_playlist_callback_not_configured(
    default_scanner: ScannerHolder,
    temp_dir_fixture: TempDir,
) {
    default_scanner.set_scan_dirs(vec![temp_dir_fixture.path().to_path_buf()]);
    default_scanner.set_thumbnail_dir(temp_dir_fixture.path().to_path_buf());
    default_scanner.set_on_song(|_pl, _songs| async {});

    let res = default_scanner.start_scan().await;

    assert_err!(res.as_ref());
    assert_matches!(
        res.unwrap_err(),
        ScannerError::PlaylistCallbackNotConfigured
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_scanner_holder_scan_lifecycle_and_subscribers(temp_dir_fixture: TempDir) {
    let playlist_contents = r#"
#EXTM3U
#EXTINF:0,stream
https://cast.animu.com.br:9079/stream
#EXTINF:0,320
https://radio.stereoanime.net/listen/stereoanime/320
"#;

    let in_dir = temp_dir_fixture.path().join("in");
    let out_dir = temp_dir_fixture.path().join("out");
    fs::create_dir_all(&in_dir).unwrap();
    fs::create_dir_all(&out_dir).unwrap();

    let mut input = File::create(in_dir.join("playlist.m3u")).unwrap();
    input.write_all(playlist_contents.as_bytes()).unwrap();

    let playlist_count = Arc::new(Mutex::new(0));
    let playlist_count_clone = playlist_count.clone();

    let scanner = ScannerHolder::new();
    scanner.set_scan_dirs(vec![in_dir.clone()]);
    scanner.set_exclude_dirs(vec![]);
    scanner.set_scan_threads(2);
    scanner.set_thumbnail_dir(out_dir.clone());
    scanner.set_artist_split(";".to_string());

    scanner.set_on_song(move |_pl_id, _songs| async move {});

    scanner.set_on_playlist(move |playlists: Vec<(Playlist, Vec<PlaylistSongId>)>| {
        let count_clone = playlist_count_clone.clone();
        async move {
            let mut count = count_clone.lock().unwrap();
            *count += playlists.len();
        }
    });

    let mut progress_rx = scanner.add_subscriber();

    let scan_res = scanner.start_scan().await;
    let mut progress_events = Vec::new();
    while let Ok(evt) = progress_rx.try_recv() {
        progress_events.push(evt);
    }

    assert_ok!(scan_res);
    assert_not_empty!(&progress_events);
    assert_eq!(*progress_events.last().unwrap(), ScanProgress::STOPPED);
    assert_eq!(*playlist_count.lock().unwrap(), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_scanner_holder_new_with_context(temp_dir_fixture: TempDir) {
    let mut mock_context = crate::context::MockScannerContext::new();
    mock_context
        .expect_scan()
        .times(1)
        .returning(|_, _, _, on_progress| {
            on_progress(ScanProgress::STOPPED);
            Box::pin(async { Ok(()) })
        });

    let scanner = ScannerHolder::new_with_context(Box::new(mock_context));
    scanner.set_scan_dirs(vec![temp_dir_fixture.path().to_path_buf()]);
    scanner.set_thumbnail_dir(temp_dir_fixture.path().to_path_buf());
    scanner.set_on_song(|_pl, _songs| async {});
    scanner.set_on_playlist(|_pls| async {});

    let mut progress_rx = scanner.add_subscriber();
    let res = scanner.start_scan().await;

    assert_ok!(res);
    assert_eq!(progress_rx.try_recv().unwrap(), ScanProgress::STOPPED);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_scanner_holder_min_song_duration_default_and_clamp(default_scanner: ScannerHolder) {
    assert_eq!(default_scanner.get_min_song_duration(), 30);

    default_scanner.set_min_song_duration(12);
    assert_eq!(default_scanner.get_min_song_duration(), 12);

    default_scanner.set_min_song_duration(0);
    assert_eq!(default_scanner.get_min_song_duration(), 0);

    default_scanner.set_min_song_duration(-5);
    assert_eq!(default_scanner.get_min_song_duration(), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_scanner_holder_forwards_min_song_duration_to_context(temp_dir_fixture: TempDir) {
    let seen_duration = Arc::new(Mutex::new(None));
    let seen_duration_clone = Arc::clone(&seen_duration);
    let mut mock_context = crate::context::MockScannerContext::new();
    mock_context
        .expect_scan()
        .times(1)
        .returning(move |params, _, _, on_progress| {
            *seen_duration_clone.lock().unwrap() = Some(params.min_song_duration_secs);
            on_progress(ScanProgress::STOPPED);
            Box::pin(async { Ok(()) })
        });
    let scanner = ScannerHolder::new_with_context(Box::new(mock_context));
    scanner.set_scan_dirs(vec![temp_dir_fixture.path().to_path_buf()]);
    scanner.set_thumbnail_dir(temp_dir_fixture.path().to_path_buf());
    scanner.set_on_song(|_pl, _songs| async {});
    scanner.set_on_playlist(|_pls| async {});
    scanner.set_min_song_duration(45);

    let res = scanner.start_scan().await;

    assert_ok!(res);
    assert_eq!(*seen_duration.lock().unwrap(), Some(45));
}
