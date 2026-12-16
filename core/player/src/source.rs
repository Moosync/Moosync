use std::{
    error::Error,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use async_trait::async_trait;
use extensions_proto::moosync::types::PlaybackDetailsRequestedResponse;
use songs_proto::moosync::types::Song;
pub use types::player::{AudioCacheContext, ValidSrc};
use types::prelude::SongsExt;

use crate::error::PlayerError;

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn is_valid_local_path(path: &Path, allow_content_uri: bool) -> bool {
    if allow_content_uri && path.to_string_lossy().starts_with("content://") {
        return true;
    }
    path.exists()
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn get_valid_src(song: &'_ Song) -> Result<ValidSrc<'_>, PlayerError> {
    let path_opt = song
        .get_path()
        .map(|p| PathBuf::from(p.as_ref()))
        .filter(|p| is_valid_local_path(p, cfg!(target_os = "android")));
    if let Some(path) = path_opt {
        return Ok(ValidSrc::Path(path));
    }
    if let Some(pb) = song.get_valid_playback_url() {
        return Ok(ValidSrc::new_url_with_cache_key(
            pb.url.as_str(),
            pb.decryption_key.clone(),
            pb.cache_key.clone(),
        ));
    }
    Err(PlayerError::NoSrcFound(Box::new(song.clone())))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn get_cached_expired_src<'a>(
    song: &'a Song,
    audio_cache: &dyn AudioCacheContext,
) -> Option<ValidSrc<'a>> {
    let pb = song.song.as_ref()?.playback_url.as_ref()?;
    if pb.url.is_empty() {
        return None;
    }
    if audio_cache.is_completely_cached(
        pb.url.as_str(),
        pb.cache_key.as_deref(),
        pb.decryption_key.as_deref(),
    ) {
        return Some(ValidSrc::new_url_with_cache_key(
            pb.url.as_str(),
            pb.decryption_key.clone(),
            pb.cache_key.clone(),
        ));
    }
    None
}

pub struct FallbackResolution {
    pub extension: Option<String>,
    pub response: PlaybackDetailsRequestedResponse,
}

#[async_trait]
pub trait SourceResolver: Send + Sync {
    async fn resolve(
        &self,
        song: &Song,
        is_prefetch: bool,
    ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn Error + Send + Sync>>;

    async fn resolve_fallback(
        &self,
        song: &Song,
        is_prefetch: bool,
    ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn Error + Send + Sync>>;

    async fn resolve_fallback_excluding(
        &self,
        song: &Song,
        is_prefetch: bool,
        _excluded_extensions: &[String],
    ) -> Result<FallbackResolution, Box<dyn Error + Send + Sync>> {
        let response = self.resolve_fallback(song, is_prefetch).await?;
        Ok(FallbackResolution {
            extension: None,
            response,
        })
    }
}

struct ActiveResolutionGuard {
    counter: Arc<AtomicUsize>,
}

impl ActiveResolutionGuard {
    #[tracing::instrument(level = "trace", skip_all)]
    fn enter(counter: &Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::AcqRel);
        Self {
            counter: Arc::clone(counter),
        }
    }
}

impl Drop for ActiveResolutionGuard {
    #[tracing::instrument(level = "trace", skip_all)]
    fn drop(&mut self) { self.counter.fetch_sub(1, Ordering::AcqRel); }
}

pub(crate) struct SourceResolverHolder {
    resolver: Mutex<Option<Arc<dyn SourceResolver>>>,
    active_resolutions: Arc<AtomicUsize>,
}

impl SourceResolverHolder {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self {
        Self {
            resolver: Mutex::new(None),
            active_resolutions: Arc::new(AtomicUsize::new(0)),
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn is_resolving_active(&self) -> bool {
        self.active_resolutions.load(Ordering::Acquire) > 0
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_resolver(&self, resolver: Arc<dyn SourceResolver>) {
        let mut r = self.resolver.lock().unwrap();
        *r = Some(resolver);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn resolve(
        &self,
        song: &Song,
        is_prefetch: bool,
    ) -> Result<PlaybackDetailsRequestedResponse, PlayerError> {
        let resolver = {
            let resolver_lock = self.resolver.lock().unwrap();
            let Some(ref resolver) = *resolver_lock else {
                return Err(PlayerError::PlaybackUrlResolutionFailed(
                    "Resolver not set".to_string(),
                ));
            };
            resolver.clone()
        };
        let _guard = (!is_prefetch).then(|| ActiveResolutionGuard::enter(&self.active_resolutions));
        tracing::debug!("Resolving playback details for song: {:?}", song);
        resolver.resolve(song, is_prefetch).await.map_err(|e| {
            PlayerError::PlaybackUrlResolutionFailed(format!("Resolver failed: {}", e))
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn resolve_fallback(
        &self,
        song: &Song,
        is_prefetch: bool,
    ) -> Result<PlaybackDetailsRequestedResponse, PlayerError> {
        let resolver = {
            let resolver_lock = self.resolver.lock().unwrap();
            let Some(ref resolver) = *resolver_lock else {
                return Err(PlayerError::PlaybackUrlResolutionFailed(
                    "Resolver not set".to_string(),
                ));
            };
            resolver.clone()
        };
        let _guard = (!is_prefetch).then(|| ActiveResolutionGuard::enter(&self.active_resolutions));
        tracing::debug!("Resolving fallback playback details for song: {:?}", song);
        resolver
            .resolve_fallback(song, is_prefetch)
            .await
            .map_err(|e| {
                PlayerError::PlaybackUrlResolutionFailed(format!("Resolver failed: {}", e))
            })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn resolve_fallback_excluding(
        &self,
        song: &Song,
        is_prefetch: bool,
        excluded_extensions: &[String],
    ) -> Result<FallbackResolution, PlayerError> {
        let resolver = {
            let resolver_lock = self.resolver.lock().unwrap();
            let Some(ref resolver) = *resolver_lock else {
                return Err(PlayerError::PlaybackUrlResolutionFailed(
                    "Resolver not set".to_string(),
                ));
            };
            resolver.clone()
        };
        let _guard = (!is_prefetch).then(|| ActiveResolutionGuard::enter(&self.active_resolutions));
        tracing::debug!(
            "Resolving fallback playback details for song (excluding {:?}): {:?}",
            excluded_extensions,
            song
        );
        resolver
            .resolve_fallback_excluding(song, is_prefetch, excluded_extensions)
            .await
            .map_err(|e| {
                PlayerError::PlaybackUrlResolutionFailed(format!("Fallback resolver failed: {}", e))
            })
    }
}
