pub mod backend;
#[cfg(test)]
mod cache_test;
pub mod error;
pub mod manager;
pub mod models;

use std::sync::{Arc, OnceLock};

pub use backend::CacheBackend;
pub use error::CacheError;
pub use manager::CacheManager;
pub use models::{
    AppCacheEntry, CacheCategory, CacheReport, DiskCacheFilter, DiskCacheRecord,
    ExtensionCacheEntry, ExtensionCacheStats, InstalledExtensionInfo, OrphanCacheEntry,
    OrphanCacheKind,
};

/// Symmetric encryption hook used by [`CacheManager`] to protect sensitive
/// cache files.
pub trait CacheCrypto: Send + Sync {
    /// Encrypts plaintext bytes for at-rest storage.
    fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>, CacheError>;

    /// Decrypts bytes previously produced by [`CacheCrypto::encrypt`].
    fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>, CacheError>;
}

static GLOBAL_BACKEND: OnceLock<Arc<dyn CacheBackend>> = OnceLock::new();
static GLOBAL_CRYPTO: OnceLock<Arc<dyn CacheCrypto>> = OnceLock::new();

/// Registers the global cache metadata backend once at startup.
#[tracing::instrument(level = "debug", skip_all)]
pub fn set_backend(backend: Arc<dyn CacheBackend>) { let _ = GLOBAL_BACKEND.set(backend); }

/// Returns the registered global cache metadata backend, if any.
#[tracing::instrument(level = "debug", skip_all)]
pub fn get_backend() -> Option<Arc<dyn CacheBackend>> { GLOBAL_BACKEND.get().cloned() }

/// Registers the global cache encryption provider once at startup.
#[tracing::instrument(level = "debug", skip_all)]
pub fn set_crypto(crypto: Arc<dyn CacheCrypto>) { let _ = GLOBAL_CRYPTO.set(crypto); }

/// Returns the registered global cache encryption provider, if any.
#[tracing::instrument(level = "debug", skip_all)]
pub fn get_crypto() -> Option<Arc<dyn CacheCrypto>> { GLOBAL_CRYPTO.get().cloned() }
