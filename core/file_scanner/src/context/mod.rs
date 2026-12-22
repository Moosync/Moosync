use std::path::PathBuf;

use async_trait::async_trait;

use crate::{OnPlaylistScanned, OnProgressUpdated, OnSongScanned, error::ScannerError};

#[cfg(target_os = "android")]
pub mod android;
#[cfg(not(target_os = "android"))]
pub mod desktop;

#[cfg(target_os = "android")]
pub use android::AndroidScannerContext;
#[cfg(not(target_os = "android"))]
pub use desktop::DesktopScannerContext;

pub const DEFAULT_MIN_SONG_DURATION_SECS: i64 = 30;

#[derive(Clone, Debug)]
pub struct ScanParameters {
    pub scan_dirs: Vec<PathBuf>,
    pub exclude_dirs: Vec<PathBuf>,
    pub thumbnail_dir: PathBuf,
    pub artist_split: String,
    pub scan_threads: Option<i32>,
    pub min_song_duration_secs: i64,
}

impl Default for ScanParameters {
    fn default() -> Self {
        Self {
            scan_dirs: Vec::new(),
            exclude_dirs: Vec::new(),
            thumbnail_dir: PathBuf::new(),
            artist_split: String::new(),
            scan_threads: None,
            min_song_duration_secs: DEFAULT_MIN_SONG_DURATION_SECS,
        }
    }
}

#[async_trait]
#[cfg_attr(test, mockall::automock)]
pub trait ScannerContext: Send + Sync {
    async fn scan(
        &self,
        params: ScanParameters,
        on_song: &OnSongScanned,
        on_playlist: &OnPlaylistScanned,
        on_progress: &OnProgressUpdated,
    ) -> Result<(), ScannerError>;
}
