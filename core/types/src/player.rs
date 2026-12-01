use std::{
    borrow::Cow,
    fmt::Display,
    io::{Read, Seek},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use extensions_proto::moosync::types::{PlayerState, player_event::Event as PlayerEvent};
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
    },
}

impl Display for ValidSrc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ValidSrc::Path(path) => write!(f, "{}", path.display()),
            ValidSrc::Url {
                url,
                decryption_key,
                ..
            } => {
                if decryption_key.is_some() {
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
            } => f
                .debug_struct("Url")
                .field("url", url)
                .field(
                    "decryption_key",
                    &decryption_key.as_ref().map(|_| "[REDACTED]"),
                )
                .field("cache_key", cache_key)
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
            } => ValidSrc::Url {
                url: Cow::Owned(url.into_owned()),
                decryption_key: decryption_key.map(|k| Cow::Owned(k.into_owned())),
                cache_key: cache_key.map(|k| Cow::Owned(k.into_owned())),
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
    #[error("Audio device error: {0}")]
    AudioDevice(String),
    #[error("IO Error: {0}")]
    IoError(#[from] std::io::Error),
    #[error("Failed to parse stored player data: {0}")]
    ParseError(#[from] DecodeError),
    #[error("Custom player error: {0}")]
    Custom(String),
}

impl From<rodio::DeviceSinkError> for PlayerError {
    #[tracing::instrument(level = "debug", skip_all)]
    fn from(e: rodio::DeviceSinkError) -> Self { PlayerError::AudioDevice(e.to_string()) }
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

pub trait CachedStream: Read + Seek + Send {
    fn total_size(&self) -> Option<u64>;
}

pub trait AudioCacheContext: Send + Sync {
    fn register_key(&self, url: &str, cache_key: &str);
    fn open_stream(
        &self,
        url: &str,
        decryption_key: Option<&str>,
    ) -> std::io::Result<Box<dyn CachedStream>>;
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
    fn get_volume(&self) -> Result<u8, PlayerError>;
    async fn seek(&self, pos: Duration) -> Result<(), PlayerError>;
    fn get_current_pos(&self) -> Result<Duration, PlayerError>;
    fn get_player_state(&self) -> Result<PlayerState, PlayerError>;
    async fn can_play(&self, src: &ValidSrc<'_>) -> bool;
    async fn set_src<'a>(
        &self,
        src: ValidSrc<'a>,
        events_tx: UnboundedSender<PlayerEvent>,
    ) -> Result<(), PlayerError>;
    #[tracing::instrument(level = "debug", skip_all)]
    fn set_audio_cache_context(&self, _context: Arc<dyn AudioCacheContext>) {}
    #[tracing::instrument(level = "debug", skip_all)]
    fn supports_gapless(&self) -> bool { false }
    #[tracing::instrument(level = "debug", skip_all)]
    fn supports_crossfade(&self) -> bool { false }
    #[tracing::instrument(level = "debug", skip_all)]
    fn supports_normalization(&self) -> bool { false }
    #[tracing::instrument(level = "debug", skip_all)]
    fn set_config(&self, _config: PlaybackAudioConfig) {}
    #[tracing::instrument(level = "debug", skip_all)]
    fn on_transition_subscriber(&self) -> Option<&SubscriberList<()>> { None }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn queue_next_src<'a>(
        &self,
        _src: ValidSrc<'a>,
        _events_tx: UnboundedSender<PlayerEvent>,
    ) -> Result<bool, PlayerError> {
        Ok(false)
    }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn trigger_queued_crossfade(&self, _duration: Duration) -> Result<bool, PlayerError> {
        Ok(false)
    }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn cancel_queued_next(&self) -> Result<(), PlayerError> { Ok(()) }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn fade_out(&self, _duration: Duration) -> Result<(), PlayerError> { Ok(()) }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn fade_in_src<'a>(
        &self,
        src: ValidSrc<'a>,
        _duration: Duration,
        events_tx: UnboundedSender<PlayerEvent>,
    ) -> Result<(), PlayerError> {
        self.set_src(src, events_tx).await
    }
}
