use std::{fs, path::PathBuf};

use async_trait::async_trait;
use lazy_static::lazy_static;
use regex::Regex;

use crate::{
    FileList, OnPlaylistScanned, OnProgressUpdated, OnSongScanned, ScanProgress,
    context::{ScanParameters, ScannerContext},
    error::ScannerError,
};

pub mod image_processor;
#[cfg(test)]
mod image_processor_test;
pub mod lyrics_scanner;
#[cfg(test)]
mod lyrics_scanner_test;
#[cfg(test)]
mod mod_test;
pub mod playlist_scanner;
#[cfg(test)]
mod playlist_scanner_test;
pub mod song_scanner;
#[cfg(test)]
mod song_scanner_test;

use self::{playlist_scanner::PlaylistScanner, song_scanner::SongScanner};

#[tracing::instrument(level = "debug", skip_all)]
pub fn get_files_recursively(
    dir: PathBuf,
    exclude_dirs: &[PathBuf],
) -> Result<FileList, ScannerError> {
    tracing::trace!("Scanning dir {:?}", dir);
    let mut file_list = vec![];
    let mut playlist_list = vec![];
    if exclude_dirs.iter().any(|ex| dir.starts_with(ex)) {
        return Ok(FileList {
            file_list,
            playlist_list,
        });
    }
    if !dir.exists() {
        return Ok(FileList {
            file_list,
            playlist_list,
        });
    }
    if dir.is_file() {
        process_single_file(dir, &mut file_list, &mut playlist_list)?;
    } else if dir.is_dir() {
        process_directory(dir, exclude_dirs, &mut file_list, &mut playlist_list)?;
    }
    Ok(FileList {
        file_list,
        playlist_list,
    })
}

#[tracing::instrument(level = "debug", skip_all)]
fn process_single_file(
    path: PathBuf,
    files: &mut Vec<(PathBuf, f64)>,
    playlists: &mut Vec<PathBuf>,
) -> Result<(), ScannerError> {
    lazy_static! {
        static ref SONG_RE: Regex = Regex::new("flac|mp3|ogg|m4a|webm|wav|wv|aac|opus").unwrap();
        static ref PLAYLIST_RE: Regex = Regex::new("m3u|m3u8").unwrap();
    }
    let Ok(metadata) = fs::metadata(&path) else {
        return Ok(());
    };
    let extension = path
        .extension()
        .unwrap_or_default()
        .to_str()
        .unwrap_or_default();
    if extension.is_empty() {
        return Ok(());
    }
    if SONG_RE.is_match(extension) {
        files.push((path.clone(), metadata.len() as f64));
    }
    if PLAYLIST_RE.is_match(extension) {
        playlists.push(path);
    }
    Ok(())
}

#[tracing::instrument(level = "debug", skip_all)]
fn process_directory(
    path: PathBuf,
    exclude_dirs: &[PathBuf],
    files: &mut Vec<(PathBuf, f64)>,
    playlists: &mut Vec<PathBuf>,
) -> Result<(), ScannerError> {
    let dir_entries = fs::read_dir(path).map_err(ScannerError::Io)?;
    for entry in dir_entries.flatten() {
        let res = get_files_recursively(entry.path(), exclude_dirs)?;
        files.extend(res.file_list);
        playlists.extend(res.playlist_list);
    }
    Ok(())
}

#[derive(Default)]
pub struct DesktopScannerContext;

impl DesktopScannerContext {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self { Self }
}

#[async_trait]
impl ScannerContext for DesktopScannerContext {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn scan(
        &self,
        params: ScanParameters,
        on_song: &OnSongScanned,
        on_playlist: &OnPlaylistScanned,
        on_progress: &OnProgressUpdated,
    ) -> Result<(), ScannerError> {
        let mut file_list = FileList {
            file_list: Vec::new(),
            playlist_list: Vec::new(),
        };
        for dir in params.scan_dirs {
            let res = get_files_recursively(dir, &params.exclude_dirs)?;
            file_list.file_list.extend(res.file_list);
            file_list.playlist_list.extend(res.playlist_list);
        }

        let song_scanner = SongScanner::new(
            &file_list,
            params.thumbnail_dir,
            params.artist_split,
            params.scan_threads,
            params.min_song_duration_secs,
        );
        let playlist_scanner = PlaylistScanner::new(&file_list);

        let total_songs = file_list.file_list.len();
        on_progress(ScanProgress::PROGRESS(0));
        let mut scanned_count = 0;

        song_scanner
            .scan(&mut scanned_count, total_songs, on_song, on_progress)
            .await?;

        let parsed_playlists = playlist_scanner.scan()?;
        on_playlist(parsed_playlists).await;

        on_progress(ScanProgress::STOPPED);
        Ok(())
    }
}
