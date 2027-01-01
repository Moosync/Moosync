pub(crate) mod dash;
pub mod downloader;
pub(crate) mod hls;
pub(crate) mod http;
pub mod reader;
pub(crate) mod sabr;
pub mod sparse_file;

#[cfg(test)]
mod cache_test;
#[cfg(test)]
mod dash_test;
#[cfg(test)]
mod hls_test;
#[cfg(test)]
mod http_test;

use std::{
    collections::HashMap,
    io::{Error as IoError, ErrorKind, Result as IoResult},
    path::PathBuf,
    sync::{Arc, Mutex, RwLock, Weak},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use cache::{CacheBackend, CacheCategory, CacheManager};
use extensions_proto::moosync::types::PlaybackDetailsRequestedResponse;
use prost::Message;
use types::{
    player::{AudioCacheContext, AudioCacheStatus, CachedStream, ValidSrc},
    subscription::SubscriberList,
};

use self::{
    downloader::{ChunkCacheSession, SessionShared},
    reader::CachedHttpReader,
    sparse_file::{SparseCacheFile, hash_key},
};

const AUDIO_CACHE_OWNER: &str = "app";

/// Opens an ephemeral in-memory stream (zero disk I/O) backed by the registered
/// [`CacheDownloader`](downloader::CacheDownloader) pipeline.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn open_in_memory_stream(
    url: &str,
    start_ms: u64,
    decryption_key: Option<&str>,
) -> IoResult<Box<dyn CachedStream>> {
    open_in_memory_stream_with_mode(url, start_ms, decryption_key, false)
}

/// Opens an ephemeral in-memory stream allowing encrypted manifests when
/// `allow_encrypted` is set.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn open_in_memory_stream_with_mode(
    url: &str,
    start_ms: u64,
    decryption_key: Option<&str>,
    allow_encrypted: bool,
) -> IoResult<Box<dyn CachedStream>> {
    let decryption_key_hash = decryption_key.map(hash_key);
    let session = ChunkCacheSession::open_in_memory(
        url.to_string(),
        start_ms,
        decryption_key_hash,
        allow_encrypted,
    )?;
    Ok(Box::new(CachedHttpReader::new(session)))
}

/// Fallback audio cache context used when caching is disabled.
pub struct NoopAudioCacheContext;

impl AudioCacheContext for NoopAudioCacheContext {
    #[tracing::instrument(level = "trace", skip_all)]
    fn is_enabled(&self) -> bool { false }

    #[tracing::instrument(level = "debug", skip_all)]
    fn register_key(&self, _url: &str, _cache_key: &str) {}

    #[tracing::instrument(level = "debug", skip_all)]
    fn open_stream(
        &self,
        _url: &str,
        _decryption_key: Option<&str>,
    ) -> IoResult<Box<dyn CachedStream>> {
        Err(IoError::new(
            ErrorKind::Unsupported,
            "Audio caching is disabled",
        ))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn open_widevine_stream(&self, _url: &str) -> IoResult<Box<dyn CachedStream>> {
        Err(IoError::new(
            ErrorKind::Unsupported,
            "Audio caching is disabled",
        ))
    }
}

/// Disk-backed audio cache context that deduplicates active download sessions
/// by cache key.
pub struct DiskAudioCacheContext {
    cache_manager: Arc<CacheManager>,
    url_keys: RwLock<HashMap<String, String>>,
    active_sessions: Mutex<HashMap<String, Weak<SessionShared>>>,
    on_status_changed: SubscriberList<(String, AudioCacheStatus)>,
}

impl DiskAudioCacheContext {
    /// Creates a disk-backed audio cache context using the default cache
    /// backend.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(cache_dir: PathBuf) -> Self {
        Self {
            cache_manager: Arc::new(CacheManager::new(cache_dir)),
            url_keys: RwLock::new(HashMap::new()),
            active_sessions: Mutex::new(HashMap::new()),
            on_status_changed: SubscriberList::new(),
        }
    }

    /// Creates a disk-backed audio cache context with a custom
    /// [`CacheBackend`].
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn with_backend(cache_dir: PathBuf, backend: Arc<dyn CacheBackend>) -> Self {
        Self {
            cache_manager: Arc::new(CacheManager::with_backend(cache_dir, backend)),
            url_keys: RwLock::new(HashMap::new()),
            active_sessions: Mutex::new(HashMap::new()),
            on_status_changed: SubscriberList::new(),
        }
    }

    /// Resolves the registered stable cache key for `url`, falling back to
    /// `url`.
    #[tracing::instrument(level = "debug", skip_all)]
    fn resolve_cache_key(&self, url: &str) -> String {
        self.url_keys
            .read()
            .unwrap()
            .get(url)
            .cloned()
            .unwrap_or_else(|| url.to_string())
    }

    /// Returns the encrypted Widevine prefetch sidecar path for `song_id`.
    #[tracing::instrument(level = "trace", skip_all)]
    fn widevine_sidecar_path(&self, song_id: &str) -> PathBuf {
        let name = hash_key(&format!("wv:{song_id}"));
        self.cache_manager
            .audio_cache_dir()
            .join(format!("{name}.wv"))
    }

    /// Reads and decodes a stored Widevine response without rejecting expired
    /// entries.
    #[tracing::instrument(level = "debug", skip_all)]
    fn read_widevine_sidecar(&self, song_id: &str) -> Option<PlaybackDetailsRequestedResponse> {
        let path = self.widevine_sidecar_path(song_id);
        let bytes = match self.cache_manager.read_secure(&path) {
            Ok(Some(data)) => data,
            Ok(None) => return None,
            Err(err) => {
                tracing::error!("Failed to read Widevine sidecar for {song_id}: {err:?}");
                return None;
            }
        };
        match PlaybackDetailsRequestedResponse::decode(bytes.as_slice()) {
            Ok(resp) if !resp.url.is_empty() && resp.widevine.is_some() => Some(resp),
            Ok(_) => None,
            Err(err) => {
                tracing::error!("Failed to decode Widevine sidecar for {song_id}: {err:?}");
                None
            }
        }
    }

    /// Returns `true` when `resp.expires_at` is unset or still in the future.
    #[tracing::instrument(level = "trace", skip_all)]
    fn is_response_unexpired(resp: &PlaybackDetailsRequestedResponse) -> bool {
        let Some(expires_at) = resp.expires_at.as_ref() else {
            return true;
        };
        let Ok(secs) = u64::try_from(expires_at.seconds) else {
            return false;
        };
        let nanos = u32::try_from(expires_at.nanos).unwrap_or(0);
        let expire_duration = Duration::new(secs, nanos);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        expire_duration > now
    }

    /// Attaches to an active session for `cache_key` or opens a new background
    /// session.
    #[tracing::instrument(level = "debug", skip_all)]
    fn acquire_session(
        &self,
        url: &str,
        cache_key: &str,
        decryption_key_hash: Option<String>,
        allow_encrypted: bool,
    ) -> IoResult<ChunkCacheSession> {
        let mut sessions = self.active_sessions.lock().unwrap();
        sessions.retain(|_, weak| weak.strong_count() > 0);

        if let Some(existing) = sessions.get(cache_key).and_then(Weak::upgrade)
            && let Some(session) = ChunkCacheSession::attach(existing)
        {
            return Ok(session);
        }

        let session = ChunkCacheSession::open_with_notifier(
            url.to_string(),
            Arc::clone(&self.cache_manager),
            cache_key.to_string(),
            decryption_key_hash,
            allow_encrypted,
            Some(self.on_status_changed.clone()),
        )?;
        sessions.insert(cache_key.to_string(), Arc::downgrade(&session.shared));
        Ok(session)
    }
}

impl AudioCacheContext for DiskAudioCacheContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn register_key(&self, url: &str, cache_key: &str) {
        self.url_keys
            .write()
            .unwrap()
            .insert(url.to_string(), cache_key.to_string());
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn open_stream(
        &self,
        url: &str,
        decryption_key: Option<&str>,
    ) -> IoResult<Box<dyn CachedStream>> {
        let cache_key = self.resolve_cache_key(url);
        let decryption_key_hash = decryption_key.map(hash_key);

        let session = self.acquire_session(url, &cache_key, decryption_key_hash, false)?;
        Ok(Box::new(CachedHttpReader::new(session)))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn open_widevine_stream(&self, url: &str) -> IoResult<Box<dyn CachedStream>> {
        let cache_key = self.resolve_cache_key(url);
        let session = self.acquire_session(url, &cache_key, None, true)?;
        Ok(Box::new(CachedHttpReader::new(session)))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn cache_status_widevine(&self, url: &str, cache_key: Option<&str>) -> AudioCacheStatus {
        self.cache_status(url, cache_key, None)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_persistent_license(&self, cache_key: &str) -> Option<String> {
        SparseCacheFile::read_persistent_license(&self.cache_manager, cache_key)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_persistent_license(&self, cache_key: &str, license_id: Option<&str>) {
        if let Err(err) =
            SparseCacheFile::write_persistent_license(&self.cache_manager, cache_key, license_id)
        {
            tracing::error!("Failed to persist Widevine license ID for {cache_key}: {err:?}");
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn load_prefetched_widevine(&self, song_id: &str) -> Option<PlaybackDetailsRequestedResponse> {
        let resp = self.read_widevine_sidecar(song_id)?;
        Self::is_response_unexpired(&resp).then_some(resp)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn store_prefetched_widevine(
        &self,
        song_id: &str,
        response: &PlaybackDetailsRequestedResponse,
    ) {
        if response.widevine.is_none() || response.url.is_empty() {
            return;
        }
        let path = self.widevine_sidecar_path(song_id);
        let encoded = response.encode_to_vec();
        if let Err(err) = self.cache_manager.write_secure(
            CacheCategory::AudioCache,
            AUDIO_CACHE_OWNER,
            &path,
            &encoded,
        ) {
            tracing::error!("Failed to store encrypted Widevine sidecar for {song_id}: {err:?}");
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn load_offline_widevine_src(&self, song_id: &str) -> Option<ValidSrc<'static>> {
        let resp = self.read_widevine_sidecar(song_id)?;
        let cache_key = resp
            .cache_key
            .as_deref()
            .filter(|k| !k.is_empty())
            .unwrap_or(resp.url.as_str());
        if !SparseCacheFile::is_complete(&self.cache_manager, cache_key, None) {
            return None;
        }
        SparseCacheFile::read_persistent_license(&self.cache_manager, cache_key)?;
        Some(
            ValidSrc::new_url_with_cache_key(resp.url, None::<String>, resp.cache_key)
                .with_widevine(resp.widevine),
        )
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn is_completely_cached(
        &self,
        url: &str,
        cache_key: Option<&str>,
        decryption_key: Option<&str>,
    ) -> bool {
        let resolved_key = cache_key
            .filter(|k| !k.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.resolve_cache_key(url));
        let decryption_key_hash = decryption_key.map(hash_key);
        SparseCacheFile::is_complete(
            &self.cache_manager,
            &resolved_key,
            decryption_key_hash.as_deref(),
        )
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn cache_status(
        &self,
        url: &str,
        cache_key: Option<&str>,
        decryption_key: Option<&str>,
    ) -> AudioCacheStatus {
        let resolved_key = cache_key
            .filter(|k| !k.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.resolve_cache_key(url));
        let decryption_key_hash = decryption_key.map(hash_key);
        if SparseCacheFile::is_complete(
            &self.cache_manager,
            &resolved_key,
            decryption_key_hash.as_deref(),
        ) {
            return AudioCacheStatus::Cached;
        }
        let mut sessions = self.active_sessions.lock().unwrap();
        sessions.retain(|_, weak| weak.strong_count() > 0);
        if let Some(shared) = sessions.get(&resolved_key).and_then(Weak::upgrade) {
            let state = shared.state.lock().unwrap();
            if state.store.meta.complete {
                return AudioCacheStatus::Cached;
            }
            if state.fatal_error.is_none() {
                return AudioCacheStatus::Downloading;
            }
        }
        AudioCacheStatus::None
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_cache_status_changed(&self) -> Option<&SubscriberList<(String, AudioCacheStatus)>> {
        Some(&self.on_status_changed)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn invalidate_key(&self, cache_key: &str) {
        if cache_key.is_empty() {
            return;
        }
        {
            let mut sessions = self.active_sessions.lock().unwrap();
            sessions.remove(cache_key);
        }
        {
            let mut url_keys = self.url_keys.write().unwrap();
            url_keys.retain(|url, key| key != cache_key && url != cache_key);
        }
        let audio_dir = self.cache_manager.audio_cache_dir();
        let safe_name = hash_key(cache_key);
        for ext in ["part", "meta"] {
            let path = audio_dir.join(format!("{safe_name}.{ext}"));
            if let Err(err) = self.cache_manager.remove_file(&path) {
                tracing::warn!("Failed to remove stale cache file {:?}: {:?}", path, err);
            }
        }
        self.on_status_changed
            .emit((cache_key.to_string(), AudioCacheStatus::None));
    }
}
