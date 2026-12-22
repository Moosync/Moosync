use std::{
    fs,
    path::{Path, PathBuf},
};

use cache::{CacheCategory, CacheManager};
use lofty::{
    file::TaggedFile,
    prelude::{Accessor, AudioFile, ItemKey, TaggedFileExt},
    probe::Probe,
    read_from_path,
    tag::Tag,
};
use regex::{Regex, escape as regex_escape};
use songs_proto::{
    duration_proto::google::protobuf::Duration,
    moosync::types::{Album, Artist, Genre, InnerSong, Song, SongType},
};
use types::prelude::core_to_proto_duration;
use uuid::Uuid;

use crate::{
    FileList, OnProgressUpdated, OnSongScanned, ScanProgress,
    context::desktop::{image_processor::ImageProcessor, lyrics_scanner::LyricsScanner},
    error::ScannerError,
};

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn should_skip_short_song(song: &Song, min_duration_secs: i64) -> bool {
    if min_duration_secs <= 0 {
        return false;
    }
    song.song
        .as_ref()
        .and_then(|s| s.duration.as_ref())
        .is_some_and(|d| d.seconds < min_duration_secs)
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn check_directory(dir: PathBuf) -> Result<(), ScannerError> {
    if !dir.is_dir() {
        fs::create_dir_all(dir).map_err(ScannerError::Io)?;
    }
    Ok(())
}

#[tracing::instrument(level = "debug", skip_all)]
fn read_tagged_file(path: &Path, guess: bool) -> Result<TaggedFile, ScannerError> {
    if guess {
        Ok(read_from_path(path)?)
    } else {
        Ok(Probe::open(path)
            .map_err(ScannerError::AudioMeta)?
            .guess_file_type()
            .map_err(ScannerError::Io)?
            .read()?)
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn extract_audio_properties(file: &TaggedFile, inner_song: &mut InnerSong) {
    let properties = file.properties();
    inner_song.bitrate = Some((properties.audio_bitrate().unwrap_or_default() * 1000) as f64);
    inner_song.sample_rate = properties.sample_rate().map(|v| v as f64);
    inner_song.duration = Some(core_to_proto_duration(properties.duration()));
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn scan_directory_for_cover(path: &Path) -> Option<String> {
    let mut base_path = path.to_path_buf();
    base_path.pop();
    let Ok(files) = base_path.read_dir() else {
        return None;
    };
    for dir_entry in files.flatten() {
        let file_name = dir_entry
            .path()
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        if file_name.starts_with("cover") {
            return Some(dir_entry.path().to_string_lossy().to_string());
        }
    }
    None
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) async fn process_thumbnail(
    data: &[u8],
    path: &Path,
    size: u32,
) -> Result<(), ScannerError> {
    if path.exists() {
        return Ok(());
    }
    let picture_data = data.to_vec();
    let target_path = path.to_path_buf();
    let cache_dir = target_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
    tokio::task::spawn_blocking(move || {
        CacheManager::new(cache_dir)
            .write_with(CacheCategory::Thumbnails, "app", &target_path, |target| {
                ImageProcessor::new(&picture_data).resize(size).save(target)
            })
            .map_err(|err| ScannerError::Io(std::io::Error::other(err.to_string())))
    })
    .await
    .map_err(ScannerError::Join)?
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) async fn store_picture(
    thumbnail_dir: &Path,
    picture: &lofty::picture::Picture,
) -> Result<(PathBuf, PathBuf), ScannerError> {
    let hash = blake3::hash(picture.data()).to_hex();
    let hash_str = hash.as_str();
    let low_path = thumbnail_dir.join(format!("{}-low.webp", hash_str));
    let high_path = thumbnail_dir.join(format!("{}.webp", hash_str));

    process_thumbnail(picture.data(), &high_path, 400).await?;
    process_thumbnail(picture.data(), &low_path, 80).await?;

    Ok((
        dunce::canonicalize(high_path).map_err(ScannerError::Io)?,
        dunce::canonicalize(low_path).map_err(ScannerError::Io)?,
    ))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) async fn extract_cover_art(
    metadata: &Tag,
    path: &Path,
    thumbnail_dir: &Path,
    inner_song: &mut InnerSong,
) {
    let Some(picture) = metadata.pictures().first() else {
        inner_song.song_cover_path_high = scan_directory_for_cover(path);
        return;
    };

    match store_picture(thumbnail_dir, picture).await {
        Ok((high_path, low_path)) => {
            inner_song.song_cover_path_high = Some(high_path.to_string_lossy().to_string());
            inner_song.song_cover_path_low = Some(low_path.to_string_lossy().to_string());
        }
        Err(e) => {
            tracing::error!("Error storing picture {:?}", e);
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn parse_artists_string(artist_str: &str, artist_split: &str) -> Vec<Artist> {
    if artist_split.is_empty() {
        let trimmed = artist_str.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        return vec![Artist {
            artist_id: Some(Uuid::new_v4().to_string()),
            artist_name: Some(trimmed.to_string()),
            ..Default::default()
        }];
    }

    let regex = Regex::new(artist_split)
        .or_else(|_| Regex::new(&regex_escape(artist_split)))
        .expect("escaped regex is always valid");

    regex
        .split(artist_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| Artist {
            artist_id: Some(Uuid::new_v4().to_string()),
            artist_name: Some(s.to_string()),
            ..Default::default()
        })
        .collect()
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn extract_album(metadata: &Tag, inner_song: &InnerSong) -> Option<Album> {
    let album = metadata.album()?;
    Some(Album {
        album_id: Some(Uuid::new_v4().to_string()),
        album_name: Some(album.to_string()),
        album_coverpath_high: inner_song.song_cover_path_high.clone(),
        album_coverpath_low: inner_song.song_cover_path_low.clone(),
        album_artist: metadata
            .get_string(ItemKey::AlbumArtist)
            .map(|s| s.to_owned()),
        ..Default::default()
    })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn extract_metadata(
    metadata: &Tag,
    path: &Path,
    artist_split: &str,
    song: &mut Song,
    inner_song: &mut InnerSong,
) {
    inner_song.lyrics = LyricsScanner::extract_lyrics(metadata, path);
    inner_song.title = metadata
        .title()
        .map(|s| s.to_string())
        .or_else(|| path.file_name().map(|s| s.to_string_lossy().to_string()));
    song.artists = metadata
        .artist()
        .map(|s| parse_artists_string(&s, artist_split))
        .unwrap_or_default();
    if metadata.album().is_some() {
        inner_song.track_no = metadata
            .get_string(ItemKey::TrackNumber)
            .and_then(|s| s.parse().ok());
        song.album = extract_album(metadata, inner_song);
    }
    inner_song.year = metadata
        .date()
        .map(|d| d.year.to_string())
        .or_else(|| metadata.get_string(ItemKey::Year).map(|s| s.to_string()));
    song.genre = metadata
        .genre()
        .map(|s| {
            vec![Genre {
                genre_name: Some(s.to_string()),
                ..Default::default()
            }]
        })
        .unwrap_or_default();
}

#[tracing::instrument(level = "debug", skip_all)]
pub async fn scan_file(
    path: &PathBuf,
    thumbnail_dir: &Path,
    size: f64,
    guess: bool,
    artist_split: &str,
) -> Result<Song, ScannerError> {
    let mut inner_song = InnerSong {
        id: Some(Uuid::new_v4().to_string()),
        title: Some(path.file_name().unwrap().to_string_lossy().to_string()),
        path: Some(
            dunce::canonicalize(path)
                .map_err(ScannerError::Io)?
                .to_string_lossy()
                .to_string(),
        ),
        size: Some(size),
        duration: Some(Duration::default()),
        r#type: SongType::Local.into(),
        ..Default::default()
    };
    let mut song = Song {
        song: None,
        album: None,
        artists: vec![],
        genre: vec![],
    };
    let file = match read_tagged_file(path, guess) {
        Ok(f) => f,
        Err(_) => {
            return Ok(song);
        }
    };
    extract_audio_properties(&file, &mut inner_song);
    let mut tags = file.primary_tag();
    if tags.is_none() {
        tags = file.first_tag();
    }
    if let Some(metadata) = tags {
        extract_cover_art(metadata, path, thumbnail_dir, &mut inner_song).await;
        extract_metadata(metadata, path, artist_split, &mut song, &mut inner_song);
    }
    song.song = Some(inner_song);
    Ok(song)
}

pub struct SongScanner<'a> {
    file_list: &'a FileList,
    thumbnail_dir: PathBuf,
    artist_split: String,
    scan_threads: Option<i32>,
    min_song_duration_secs: i64,
}

impl<'a> SongScanner<'a> {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(
        file_list: &'a FileList,
        thumbnail_dir: PathBuf,
        artist_split: String,
        scan_threads: Option<i32>,
        min_song_duration_secs: i64,
    ) -> Self {
        Self {
            file_list,
            thumbnail_dir,
            artist_split,
            scan_threads,
            min_song_duration_secs: min_song_duration_secs.max(0),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn check_dirs(&self) -> Result<(), ScannerError> {
        check_directory(self.thumbnail_dir.clone())?;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn scan_song(&self, size: f64, path: PathBuf) -> Result<Song, ScannerError> {
        self.check_dirs()?;
        let thumbnail_dir = self.thumbnail_dir.clone();
        let artist_split = self.artist_split.clone();
        let mut metadata = scan_file(&path, &thumbnail_dir, size, false, &artist_split).await;
        if metadata.is_err() {
            metadata = scan_file(&path, &thumbnail_dir, size, true, &artist_split).await;
        }
        metadata
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn scan(
        &self,
        scanned_count: &mut usize,
        total_songs: usize,
        on_song: &OnSongScanned,
        on_progress: &OnProgressUpdated,
    ) -> Result<(), ScannerError> {
        let batch_size = self.scan_threads.unwrap_or(4) as usize;
        let mut scan_futures = Vec::new();
        for (file_path, size) in &self.file_list.file_list {
            scan_futures.push(self.scan_song(*size, file_path.clone()));
            if scan_futures.len() >= batch_size {
                let results = futures::future::join_all(scan_futures).await;
                scan_futures = Vec::new();
                self.process_scan_results(
                    results,
                    total_songs,
                    scanned_count,
                    on_song,
                    on_progress,
                )
                .await;
            }
        }
        if !scan_futures.is_empty() {
            let results = futures::future::join_all(scan_futures).await;
            self.process_scan_results(results, total_songs, scanned_count, on_song, on_progress)
                .await;
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn process_scan_results(
        &self,
        results: Vec<Result<Song, ScannerError>>,
        total_songs: usize,
        scanned_count: &mut usize,
        on_song: &OnSongScanned,
        on_progress: &OnProgressUpdated,
    ) {
        let mut songs = Vec::new();
        for res in results {
            if let Ok(song) = res {
                if should_skip_short_song(&song, self.min_song_duration_secs) {
                    tracing::debug!(
                        "Skipping short song (< {}s): {:?}",
                        self.min_song_duration_secs,
                        song.song.as_ref().and_then(|s| s.path.as_ref())
                    );
                } else {
                    tracing::info!("Scanned song {:?}", song);
                    songs.push(song);
                }
            } else if let Err(e) = res {
                tracing::error!("Scan error: {:?}", e);
            }
            *scanned_count += 1;
            update_scan_progress(total_songs, *scanned_count, on_progress);
        }
        if !songs.is_empty() {
            on_song(None, songs).await;
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn update_scan_progress(total: usize, current: usize, on_progress: &OnProgressUpdated) {
    if let Some(div) = (current * 100).checked_div(total) {
        on_progress(ScanProgress::PROGRESS(div as u8));
    }
}
