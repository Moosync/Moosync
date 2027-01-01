use std::{
    borrow::Cow,
    fmt::Display,
    io::{Read, Seek},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use extensions_proto::moosync::types::{
    PlaybackDetailsRequestedResponse, PlayerState, WidevineConfig,
    player_event::Event as PlayerEvent,
};
use prost::DecodeError;
use songs_proto::moosync::types::Song;
use thiserror::Error;
use tokio::sync::mpsc::UnboundedSender;

use crate::subscription::SubscriberList;

#[derive(Clone, PartialEq)]
pub enum ValidSrc<'a> {
    Path(PathBuf),
    Url {
        url: Cow<'a, str>,
        decryption_key: Option<Cow<'a, str>>,
        cache_key: Option<Cow<'a, str>>,
        widevine: Option<WidevineConfig>,
    },
}

impl Display for ValidSrc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ValidSrc::Path(path) => write!(f, "{}", path.display()),
            ValidSrc::Url {
                url,
                decryption_key,
                widevine,
                ..
            } => {
                if widevine.is_some() {
                    write!(f, "{} [widevine redacted]", url)
                } else if decryption_key.is_some() {
                    write!(f, "{} [key redacted]", url)
                } else {
                    write!(f, "{}", url)
                }
            }
        }
    }
}

impl std::fmt::Debug for ValidSrc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ValidSrc::Path(path) => f.debug_tuple("Path").field(path).finish(),
            ValidSrc::Url {
                url,
                decryption_key,
                cache_key,
                widevine,
            } => f
                .debug_struct("Url")
                .field("url", url)
                .field(
                    "decryption_key",
                    &decryption_key.as_ref().map(|_| "[REDACTED]"),
                )
                .field("cache_key", cache_key)
                .field("widevine", &widevine.as_ref().map(|_| "[REDACTED]"))
                .finish(),
        }
    }
}

impl<'a> ValidSrc<'a> {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_url(url: impl Into<Cow<'a, str>>) -> Self {
        Self::Url {
            url: url.into(),
            decryption_key: None,
            cache_key: None,
            widevine: None,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_url_with_key(
        url: impl Into<Cow<'a, str>>,
        decryption_key: Option<impl Into<Cow<'a, str>>>,
    ) -> Self {
        Self::Url {
            url: url.into(),
            decryption_key: decryption_key.map(Into::into),
            cache_key: None,
            widevine: None,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_url_with_cache_key(
        url: impl Into<Cow<'a, str>>,
        decryption_key: Option<impl Into<Cow<'a, str>>>,
        cache_key: Option<impl Into<Cow<'a, str>>>,
    ) -> Self {
        Self::Url {
            url: url.into(),
            decryption_key: decryption_key.map(Into::into),
            cache_key: cache_key.map(Into::into),
            widevine: None,
        }
    }

    /// Attaches Widevine decryption config to a URL source.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn with_widevine(mut self, widevine: Option<WidevineConfig>) -> Self {
        if let ValidSrc::Url {
            widevine: ref mut slot,
            ..
        } = self
        {
            *slot = widevine;
        }
        self
    }

    /// Returns the attached Widevine decryption config, if any.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn widevine(&self) -> Option<&WidevineConfig> {
        match self {
            ValidSrc::Path(_) => None,
            ValidSrc::Url { widevine, .. } => widevine.as_ref(),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn inner(&self) -> Cow<'_, str> {
        match self {
            ValidSrc::Path(path) => path.to_string_lossy(),
            ValidSrc::Url { url, .. } => url.clone(),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn decryption_key(&self) -> Option<Cow<'_, str>> {
        match self {
            ValidSrc::Path(_) => None,
            ValidSrc::Url { decryption_key, .. } => decryption_key.clone(),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn cache_key(&self) -> Option<Cow<'_, str>> {
        match self {
            ValidSrc::Path(_) => None,
            ValidSrc::Url { cache_key, .. } => cache_key.clone(),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn into_owned(self) -> ValidSrc<'static> {
        match self {
            ValidSrc::Path(path) => ValidSrc::Path(path),
            ValidSrc::Url {
                url,
                decryption_key,
                cache_key,
                widevine,
            } => ValidSrc::Url {
                url: Cow::Owned(url.into_owned()),
                decryption_key: decryption_key.map(|k| Cow::Owned(k.into_owned())),
                cache_key: cache_key.map(|k| Cow::Owned(k.into_owned())),
                widevine,
            },
        }
    }
}

#[derive(Debug, Error)]
pub enum PlayerError {
    #[error("No active player")]
    NoActivePlayer,
    #[error("Could not find a player to play song: {0:?}")]
    NoPlayerFound(Box<Song>),
    #[error("Could not find a src for song: {0:?}")]
    NoSrcFound(Box<Song>),
    #[error("Could not resolve playback url for song: {0}")]
    PlaybackUrlResolutionFailed(String),
    #[error("Invalid song")]
    InvalidSong,
    #[error("Failed to seek: {0}")]
    SeekError(String),
    #[error("Failed to create ffmpeg decoder: {0}")]
    DecoderError(String),
    #[error("Widevine CDM download consent required")]
    WidevineConsentRequired,
    #[error("Audio device error: {0}")]
    AudioDevice(String),
    #[error("IO Error: {0}")]
    IoError(#[from] std::io::Error),
    #[error("Failed to parse stored player data: {0}")]
    ParseError(#[from] DecodeError),
    #[error("Custom player error: {0}")]
    Custom(String),
}

pub trait PlayerEventExt {
    fn to_player_state(&self) -> Option<PlayerState>;
}

impl PlayerEventExt for PlayerEvent {
    #[tracing::instrument(level = "debug", skip_all)]
    fn to_player_state(&self) -> Option<PlayerState> {
        match self {
            PlayerEvent::Play(_) => Some(PlayerState::Playing),
            PlayerEvent::Pause(_) => Some(PlayerState::Paused),
            PlayerEvent::Ended(_) => Some(PlayerState::Stopped),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AudioCacheStatus {
    #[default]
    None,
    Downloading,
    Cached,
}

pub trait CachedStream: Read + Seek + Send {
    fn total_size(&self) -> Option<u64>;

    #[tracing::instrument(level = "trace", skip_all)]
    fn is_seekable(&self) -> bool { self.total_size().is_some() }
}

pub trait AudioCacheContext: Send + Sync {
    #[tracing::instrument(level = "trace", skip_all)]
    fn is_enabled(&self) -> bool { true }
    fn register_key(&self, url: &str, cache_key: &str);
    fn open_stream(
        &self,
        url: &str,
        decryption_key: Option<&str>,
    ) -> std::io::Result<Box<dyn CachedStream>>;
    #[tracing::instrument(level = "debug", skip_all)]
    fn is_completely_cached(
        &self,
        _url: &str,
        _cache_key: Option<&str>,
        _decryption_key: Option<&str>,
    ) -> bool {
        false
    }
    #[tracing::instrument(level = "debug", skip_all)]
    fn cache_status(
        &self,
        _url: &str,
        _cache_key: Option<&str>,
        _decryption_key: Option<&str>,
    ) -> AudioCacheStatus {
        AudioCacheStatus::None
    }
    /// Opens a stream allowing encrypted DASH/HLS containers for Widevine
    /// decryption.
    #[tracing::instrument(level = "debug", skip_all)]
    fn open_widevine_stream(&self, url: &str) -> std::io::Result<Box<dyn CachedStream>> {
        self.open_stream(url, None)
    }
    /// Returns cache status for a Widevine stream keyed by `cache_key` or
    /// `url`.
    #[tracing::instrument(level = "debug", skip_all)]
    fn cache_status_widevine(&self, url: &str, cache_key: Option<&str>) -> AudioCacheStatus {
        self.cache_status(url, cache_key, None)
    }
    /// Reads the persisted Widevine session/key-set ID stored in `.meta`, if
    /// present.
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_persistent_license(&self, _cache_key: &str) -> Option<String> { None }
    /// Writes or clears the persisted Widevine session/key-set ID stored in
    /// `.meta`.
    #[tracing::instrument(level = "debug", skip_all)]
    fn set_persistent_license(&self, _cache_key: &str, _license_id: Option<&str>) {}
    /// Loads an unexpired encrypted prefetched Widevine response from disk
    /// cache.
    #[tracing::instrument(level = "debug", skip_all)]
    fn load_prefetched_widevine(&self, _song_id: &str) -> Option<PlaybackDetailsRequestedResponse> {
        None
    }
    /// Persists a Widevine playback response encrypted on disk under the audio
    /// cache.
    #[tracing::instrument(level = "debug", skip_all)]
    fn store_prefetched_widevine(
        &self,
        _song_id: &str,
        _response: &PlaybackDetailsRequestedResponse,
    ) {
    }
    /// Returns an offline Widevine source only if media is complete and a
    /// persistent license exists.
    #[tracing::instrument(level = "debug", skip_all)]
    fn load_offline_widevine_src(&self, _song_id: &str) -> Option<ValidSrc<'static>> { None }
    #[tracing::instrument(level = "debug", skip_all)]
    fn on_cache_status_changed(&self) -> Option<&SubscriberList<(String, AudioCacheStatus)>> {
        None
    }
    #[tracing::instrument(level = "debug", skip_all)]
    fn invalidate_key(&self, _cache_key: &str) {}
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaybackAudioConfig {
    pub gapless_enabled: bool,
    pub crossfade_duration: Duration,
    pub volume_normalization: bool,
    pub target_lufs: f32,
}

impl Default for PlaybackAudioConfig {
    #[tracing::instrument(level = "debug", skip_all)]
    fn default() -> Self {
        Self {
            gapless_enabled: true,
            crossfade_duration: Duration::ZERO,
            volume_normalization: false,
            target_lufs: -14.0,
        }
    }
}

#[async_trait]
pub trait AudioPlayerContext: Send + Sync {
    fn get_id(&self) -> &str;
    async fn play(&self) -> Result<(), PlayerError>;
    async fn pause(&self) -> Result<(), PlayerError>;
    async fn stop(&self) -> Result<(), PlayerError>;
    async fn set_volume(&self, volume: u8) -> Result<(), PlayerError>;
    async fn get_volume(&self) -> Result<u8, PlayerError>;
    async fn seek(&self, pos: Duration) -> Result<(), PlayerError>;
    fn get_current_pos(&self) -> Result<Duration, PlayerError>;
    async fn get_player_state(&self) -> Result<PlayerState, PlayerError>;
    async fn can_play(&self, src: &ValidSrc<'_>) -> bool;
    async fn set_src<'a>(
        &self,
        src: ValidSrc<'a>,
        events_tx: UnboundedSender<PlayerEvent>,
    ) -> Result<(), PlayerError>;
    #[tracing::instrument(level = "debug", skip_all)]
    fn set_audio_cache_context(&self, _context: Arc<dyn AudioCacheContext>) {}
    #[tracing::instrument(level = "debug", skip_all)]
    fn supports_normalization(&self) -> bool { false }
    #[tracing::instrument(level = "debug", skip_all)]
    fn set_config(&self, _config: PlaybackAudioConfig) {}
    #[tracing::instrument(level = "debug", skip_all)]
    fn on_transition_subscriber(&self) -> Option<&SubscriberList<()>> { None }
    /// Prefetches `src` so transition sources can consume it without blocking
    /// the audio thread.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn prefetch_next<'a>(
        &self,
        _src: ValidSrc<'a>,
        _events_tx: UnboundedSender<PlayerEvent>,
    ) -> Result<bool, PlayerError> {
        Ok(false)
    }
    /// Clears any previously prefetched next track.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn cancel_prefetch(&self) -> Result<(), PlayerError> { Ok(()) }
    /// Crossfades from the active track to `src` over `duration`; returns
    /// `Ok(false)` if unsupported.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn crossfade_to<'a>(
        &self,
        _src: ValidSrc<'a>,
        _duration: Duration,
        _events_tx: UnboundedSender<PlayerEvent>,
    ) -> Result<bool, PlayerError> {
        Ok(false)
    }
}
