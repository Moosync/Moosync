pub mod downloader;
pub mod reader;
pub mod sparse_file;

#[cfg(test)]
mod cache_test;

use std::{
    collections::HashMap,
    io::{Error as IoError, ErrorKind, Result as IoResult},
    path::PathBuf,
    sync::{Arc, Mutex, RwLock, Weak},
};

use cache::{CacheBackend, CacheManager};
use types::player::{AudioCacheContext, CachedStream};

use self::{
    downloader::{ChunkCacheSession, SessionShared},
    reader::CachedHttpReader,
    sparse_file::{SparseCacheFile, hash_key},
};

/// Fallback audio cache context used when caching is disabled.
pub struct NoopAudioCacheContext;

impl AudioCacheContext for NoopAudioCacheContext {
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
}

/// Disk-backed audio cache context that deduplicates active download sessions
/// by cache key.
pub struct DiskAudioCacheContext {
    cache_manager: Arc<CacheManager>,
    url_keys: RwLock<HashMap<String, String>>,
    active_sessions: Mutex<HashMap<String, Weak<SessionShared>>>,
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

    /// Attaches to an active session for `cache_key` or opens a new background
    /// session.
    #[tracing::instrument(level = "debug", skip_all)]
    fn acquire_session(
        &self,
        url: &str,
        cache_key: &str,
        decryption_key_hash: Option<String>,
    ) -> IoResult<ChunkCacheSession> {
        let mut sessions = self.active_sessions.lock().unwrap();
        sessions.retain(|_, weak| weak.strong_count() > 0);

        if let Some(existing) = sessions.get(cache_key).and_then(Weak::upgrade)
            && let Some(session) = ChunkCacheSession::attach(existing)
        {
            return Ok(session);
        }

        let session = ChunkCacheSession::open(
            url.to_string(),
            Arc::clone(&self.cache_manager),
            cache_key.to_string(),
            decryption_key_hash,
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

        let session = self.acquire_session(url, &cache_key, decryption_key_hash)?;
        Ok(Box::new(CachedHttpReader::new(session)))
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
}
