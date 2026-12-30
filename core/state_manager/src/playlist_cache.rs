//! Caches playlists as directed by the Playlist Cache extension. The
//! extension picks the songs, counts the results and writes the messages. Only
//! the player can write the audio cache, so each song is cached here.

use std::collections::HashMap;

use async_trait::async_trait;
use extensions::ExtensionError;
use extensions_proto::{
    moosync::types::{CustomRequest, CustomRequestResponse},
    struct_proto::google::protobuf::{Struct, Value, value::Kind},
};
use player::CacheSongOutcome;
use preferences::keys::{DISABLE_AUDIO_CACHE, PreferenceItemExt};
use prost::Message;
use songs_proto::moosync::types::Song;
use types::prelude::SongsExt;

use crate::StateManager;

/// Package name of the extension that caches playlists.
pub const PLAYLIST_CACHE_PACKAGE: &str = "app.moosync.playlist_cache";

const REQUEST_START: &str = "playlist_cache/start";
const REQUEST_RESUME: &str = "playlist_cache/resume";

#[derive(Debug, thiserror::Error)]
pub enum PlaylistCacheError {
    #[error(
        "The Playlist Cache extension is not installed. You can install it in Settings → Extensions"
    )]
    NotInstalled,

    #[error("Playlist Cache failed: {0}")]
    Extension(#[from] ExtensionError),

    #[error("Playlist Cache sent an unexpected response: {0}")]
    InvalidResponse(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SongResult {
    Cached,
    Ready,
    Failed,
}

impl SongResult {
    #[tracing::instrument(level = "debug", skip_all)]
    fn name(self) -> &'static str {
        match self {
            Self::Cached => "cached",
            Self::Ready => "ready",
            Self::Failed => "failed",
        }
    }
}

/// Everything needed from the rest of the app to cache one playlist.
#[async_trait]
pub(crate) trait PlaylistCacheHost: Send + Sync {
    async fn request(
        &self,
        request: CustomRequest,
    ) -> Result<CustomRequestResponse, PlaylistCacheError>;

    async fn cache_song(&self, index: usize) -> SongResult;
}

struct AppHost<'a> {
    state_manager: &'a StateManager,
    songs: &'a [Song],
}

#[async_trait]
impl PlaylistCacheHost for AppHost<'_> {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn request(
        &self,
        request: CustomRequest,
    ) -> Result<CustomRequestResponse, PlaylistCacheError> {
        let extension = self
            .state_manager
            .get_extension_handler()
            .get_extension(PLAYLIST_CACHE_PACKAGE)
            .map_err(|_| PlaylistCacheError::NotInstalled)?;
        Ok(extension.custom_request(request).await?)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn cache_song(&self, index: usize) -> SongResult {
        let song = &self.songs[index];
        let player = self.state_manager.get_player_handler();
        match player.cache_song(song).await {
            Ok(CacheSongOutcome::Cached) => SongResult::Cached,
            Ok(CacheSongOutcome::AlreadyCached | CacheSongOutcome::SkippedLocal) => {
                SongResult::Ready
            }
            Err(error) => {
                tracing::warn!("Failed to cache song {:?}: {:?}", song.get_title(), error);
                SongResult::Failed
            }
        }
    }
}

struct Step {
    message: Option<String>,
    song: Option<usize>,
    state: Value,
}

impl Step {
    #[tracing::instrument(level = "debug", skip_all)]
    fn parse(response: CustomRequestResponse) -> Result<Self, PlaylistCacheError> {
        let data = response.data.unwrap_or_default();
        let mut fields = Struct::decode(data.as_slice())
            .map_err(|error| PlaylistCacheError::InvalidResponse(error.to_string()))?
            .fields;
        let state = fields
            .remove("state")
            .ok_or_else(|| PlaylistCacheError::InvalidResponse("no state".to_string()))?;
        let message = match fields.remove("message").and_then(|value| value.kind) {
            Some(Kind::StringValue(message)) => Some(message),
            _ => None,
        };
        let song = match fields.remove("song").and_then(|value| value.kind) {
            Some(Kind::NumberValue(song)) => Some(song as usize),
            _ => None,
        };
        Ok(Self {
            message,
            song,
            state,
        })
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn request(request_id: &str, total: usize, fields: Vec<(&str, Value)>) -> CustomRequest {
    let mut fields: HashMap<String, Value> = fields
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect();
    fields.insert("total".to_string(), value(Kind::NumberValue(total as f64)));
    CustomRequest {
        request_id: request_id.to_string(),
        payload: Some(Struct { fields }),
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn value(kind: Kind) -> Value { Value { kind: Some(kind) } }

/// Caches a playlist of `total` songs and passes each message for the user to
/// `on_message`.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) async fn run(
    host: &dyn PlaylistCacheHost,
    total: usize,
    is_cache_disabled: bool,
    on_message: impl Fn(String) + Send,
) -> Result<(), PlaylistCacheError> {
    let disabled = value(Kind::BoolValue(is_cache_disabled));
    let start = request(REQUEST_START, total, vec![("cache_disabled", disabled)]);
    let mut step = Step::parse(host.request(start).await?)?;
    let mut first_allowed = 0;
    loop {
        if let Some(message) = step.message.take() {
            on_message(message);
        }
        let Some(song) = step.song else {
            return Ok(());
        };
        // Moving forward only guarantees that a faulty extension cannot keep
        // this running forever.
        if song < first_allowed || song >= total {
            return Err(PlaylistCacheError::InvalidResponse(format!(
                "song {song} of {total}"
            )));
        }
        first_allowed = song + 1;
        let result = host.cache_song(song).await;
        let result = value(Kind::StringValue(result.name().to_string()));
        let resume = request(
            REQUEST_RESUME,
            total,
            vec![("result", result), ("state", step.state)],
        );
        step = Step::parse(host.request(resume).await?)?;
    }
}

/// Whether playlists can be cached, which needs the Playlist Cache extension.
#[tracing::instrument(level = "debug", skip_all)]
pub fn is_available(state_manager: &StateManager) -> bool {
    state_manager
        .get_extension_handler()
        .get_extension(PLAYLIST_CACHE_PACKAGE)
        .is_ok()
}

/// Caches `songs` one after another and passes each message for the user to
/// `on_message`.
#[tracing::instrument(level = "debug", skip_all)]
pub async fn cache_playlist(
    state_manager: &StateManager,
    songs: &[Song],
    on_message: impl Fn(String) + Send,
) -> Result<(), PlaylistCacheError> {
    let is_cache_disabled = state_manager
        .get_preference_config()
        .load(&DISABLE_AUDIO_CACHE)
        .value::<bool>()
        .unwrap_or(false);
    let host = AppHost {
        state_manager,
        songs,
    };
    run(&host, songs.len(), is_cache_disabled, on_message).await
}
