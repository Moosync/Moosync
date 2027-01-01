use std::{
    collections::HashMap,
    fs,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use rstest::rstest;
use tempdir::TempDir;

use crate::{
    CacheCrypto,
    backend::CacheBackend,
    error::CacheError,
    manager::CacheManager,
    models::{
        CacheCategory, DiskCacheFilter, DiskCacheRecord, ExtensionCacheStats,
        InstalledExtensionInfo, OrphanCacheKind,
    },
};

struct XorMockCrypto(u8);

impl CacheCrypto for XorMockCrypto {
    #[tracing::instrument(level = "debug", skip_all)]
    fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>, CacheError> {
        Ok(plaintext.iter().map(|b| b ^ self.0).collect())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>, CacheError> {
        Ok(ciphertext.iter().map(|b| b ^ self.0).collect())
    }
}

#[derive(Default)]
struct MockBackendState {
    disk: HashMap<String, DiskCacheRecord>,
    ext_stats: HashMap<String, ExtensionCacheStats>,
    orphan_lyrics: (u64, u64),
}

#[derive(Default)]
struct MockCacheBackend {
    state: Mutex<MockBackendState>,
}

#[async_trait]
impl CacheBackend for MockCacheBackend {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn upsert_disk_cache(&self, entry: DiskCacheRecord) -> Result<(), CacheError> {
        self.state
            .lock()
            .unwrap()
            .disk
            .insert(entry.path.clone(), entry);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn remove_disk_cache(&self, filter: DiskCacheFilter) -> Result<(), CacheError> {
        let mut guard = self.state.lock().unwrap();
        match filter {
            DiskCacheFilter::Path(path) => {
                guard.disk.remove(&path);
            }
            DiskCacheFilter::Category(category) => {
                guard.disk.retain(|_, v| v.category != category);
            }
            DiskCacheFilter::Owner(owner) => {
                guard.disk.retain(|_, v| v.owner != owner);
            }
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_disk_cache_entries(&self) -> Result<Vec<DiskCacheRecord>, CacheError> {
        Ok(self.state.lock().unwrap().disk.values().cloned().collect())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_extension_cache_stats(&self) -> Result<Vec<ExtensionCacheStats>, CacheError> {
        Ok(self
            .state
            .lock()
            .unwrap()
            .ext_stats
            .values()
            .cloned()
            .collect())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn remove_extension_cache(&self, package_name: &str) -> Result<(), CacheError> {
        self.state.lock().unwrap().ext_stats.remove(package_name);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn clear_expired_extension_cache(&self) -> Result<u64, CacheError> {
        let mut guard = self.state.lock().unwrap();
        let mut removed = 0;
        for stat in guard.ext_stats.values_mut() {
            removed += stat.expired_count;
            stat.total_size_bytes = stat
                .total_size_bytes
                .saturating_sub(stat.expired_size_bytes);
            stat.entry_count = stat.entry_count.saturating_sub(stat.expired_count);
            stat.expired_count = 0;
            stat.expired_size_bytes = 0;
        }
        Ok(removed)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn clear_all_extension_cache(&self) -> Result<(), CacheError> {
        self.state.lock().unwrap().ext_stats.clear();
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_orphan_lyrics_stats(&self) -> Result<(u64, u64), CacheError> {
        Ok(self.state.lock().unwrap().orphan_lyrics)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn clear_orphan_lyrics(&self) -> Result<u64, CacheError> {
        let mut guard = self.state.lock().unwrap();
        let count = guard.orphan_lyrics.0;
        guard.orphan_lyrics = (0, 0);
        Ok(count)
    }
}

#[rstest]
#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_write_and_write_with_records_disk_cache() {
    let tmp = TempDir::new("moosync_cache_test").unwrap();
    let backend = Arc::new(MockCacheBackend::default());
    let manager = CacheManager::with_backend(tmp.path().to_path_buf(), backend.clone());
    let file_path = tmp.path().join("image_cache").join("cover.webp");
    let payload = b"webpdata1234";

    manager
        .write_with(CacheCategory::ImageCache, "app", &file_path, |target| {
            fs::write(target, payload)
        })
        .unwrap();
    tokio::task::yield_now().await;

    let entries = backend.get_disk_cache_entries().await.unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].size, payload.len() as u64);
    assert_eq!(entries[0].category, "image_cache");
    assert_eq!(entries[0].owner, "app");
    assert!(file_path.exists());
}

#[rstest]
#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_report_detects_orphans_and_clears_them() {
    let tmp = TempDir::new("moosync_cache_report_test").unwrap();
    let backend = Arc::new(MockCacheBackend::default());
    let manager = CacheManager::with_backend(tmp.path().to_path_buf(), backend.clone());

    let tracked_img = tmp.path().join("image_cache").join("tracked.webp");
    manager
        .write(CacheCategory::ImageCache, "app", &tracked_img, b"12345")
        .unwrap();
    tokio::task::yield_now().await;

    let untracked_img = tmp.path().join("image_cache").join("untracked.webp");
    fs::write(&untracked_img, b"abcdef").unwrap();

    let uninstalled_ext_file = tmp
        .path()
        .join("extensions")
        .join("old.ext")
        .join("data.bin");
    fs::create_dir_all(uninstalled_ext_file.parent().unwrap()).unwrap();
    fs::write(&uninstalled_ext_file, b"xyz").unwrap();

    backend
        .upsert_disk_cache(DiskCacheRecord {
            path: tmp
                .path()
                .join("image_cache")
                .join("missing.webp")
                .to_string_lossy()
                .to_string(),
            category: "image_cache".to_string(),
            owner: "app".to_string(),
            size: 99,
            created_at: 1,
            last_accessed: 1,
        })
        .await
        .unwrap();

    {
        let mut guard = backend.state.lock().unwrap();
        guard.ext_stats.insert(
            "installed.ext".to_string(),
            ExtensionCacheStats {
                package_name: "installed.ext".to_string(),
                total_size_bytes: 50,
                entry_count: 2,
                expired_count: 1,
                expired_size_bytes: 20,
            },
        );
        guard.ext_stats.insert(
            "old.ext".to_string(),
            ExtensionCacheStats {
                package_name: "old.ext".to_string(),
                total_size_bytes: 30,
                entry_count: 1,
                expired_count: 0,
                expired_size_bytes: 0,
            },
        );
        guard.orphan_lyrics = (3, 120);
    }

    let installed = vec![InstalledExtensionInfo {
        package_name: "installed.ext".to_string(),
        display_name: "Installed Ext".to_string(),
    }];

    let report = manager.get_cache_report(&installed).await.unwrap();

    assert_eq!(report.extension_caches.len(), 1);
    assert_eq!(report.extension_caches[0].db_bytes, 50);
    assert!(
        report
            .orphan_caches
            .iter()
            .any(|o| o.kind == OrphanCacheKind::UntrackedDiskFile)
    );
    assert!(
        report
            .orphan_caches
            .iter()
            .any(|o| o.kind == OrphanCacheKind::StaleDbRecord)
    );
    assert!(
        report
            .orphan_caches
            .iter()
            .any(|o| matches!(o.kind, OrphanCacheKind::UninstalledExtensionDisk(_)))
    );
    assert!(
        report
            .orphan_caches
            .iter()
            .any(|o| matches!(o.kind, OrphanCacheKind::UninstalledExtensionDb(_)))
    );
    assert!(
        report
            .orphan_caches
            .iter()
            .any(|o| o.kind == OrphanCacheKind::ExpiredExtensionDb)
    );
    assert!(
        report
            .orphan_caches
            .iter()
            .any(|o| o.kind == OrphanCacheKind::OrphanLyrics)
    );

    manager.clear_all_orphan_caches(&installed).await.unwrap();
    let after_clear = manager.get_cache_report(&installed).await.unwrap();

    assert!(after_clear.orphan_caches.is_empty());
    assert!(tracked_img.exists());
    assert!(!untracked_img.exists());
    assert!(!uninstalled_ext_file.exists());
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_evict_category_to_limit_lru() {
    let dir = TempDir::new("cache_evict_lru").unwrap();
    let backend = Arc::new(MockCacheBackend::default());
    let manager = CacheManager::with_backend(dir.path().to_path_buf(), backend.clone());

    let audio_dir = manager.audio_cache_dir();
    fs::create_dir_all(&audio_dir).unwrap();
    let old_part = audio_dir.join("old.part");
    let old_meta = audio_dir.join("old.meta");
    let new_part = audio_dir.join("new.part");
    fs::write(&old_part, vec![1u8; 60]).unwrap();
    fs::write(&old_meta, b"{}").unwrap();
    fs::write(&new_part, vec![2u8; 60]).unwrap();

    {
        let mut guard = backend.state.lock().unwrap();
        let old_path = old_part.to_string_lossy().to_string();
        let new_path = new_part.to_string_lossy().to_string();
        guard.disk.insert(
            old_path.clone(),
            DiskCacheRecord {
                path: old_path,
                category: CacheCategory::AudioCache.as_str().to_string(),
                owner: "app".to_string(),
                size: 60,
                created_at: 100,
                last_accessed: 100,
            },
        );
        guard.disk.insert(
            new_path.clone(),
            DiskCacheRecord {
                path: new_path,
                category: CacheCategory::AudioCache.as_str().to_string(),
                owner: "app".to_string(),
                size: 60,
                created_at: 200,
                last_accessed: 200,
            },
        );
    }

    let evicted = manager
        .evict_category_to_limit(CacheCategory::AudioCache, 80)
        .await
        .unwrap();

    assert_eq!(evicted, 60);
    assert!(!old_part.exists());
    assert!(!old_meta.exists());
    assert!(new_part.exists());
}

#[rstest]
#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_report_tracks_wasmtime_and_clears_top_level_untracked_files() {
    let tmp = TempDir::new("moosync_cache_top_level_test").unwrap();
    let backend = Arc::new(MockCacheBackend::default());
    let manager = CacheManager::with_backend(tmp.path().to_path_buf(), backend);

    let wasmtime_cfg = tmp.path().join("wasmtime").join("config.toml");
    fs::create_dir_all(wasmtime_cfg.parent().unwrap()).unwrap();
    fs::write(&wasmtime_cfg, b"cfg").unwrap();

    let msxt_file = tmp.path().join("app.moosync.spotify.msxt");
    fs::write(&msxt_file, b"archive").unwrap();

    let temp_dir = tmp.path().join("moosync.abc123");
    fs::create_dir_all(&temp_dir).unwrap();
    let temp_file = temp_dir.join("part.bin");
    fs::write(&temp_file, b"tmp").unwrap();

    let report = manager.get_cache_report(&[]).await.unwrap();
    let wasmtime_entry = report
        .app_caches
        .iter()
        .find(|c| c.category == CacheCategory::Wasmtime)
        .unwrap();
    assert_eq!(wasmtime_entry.size_bytes, 3);

    let untracked = report
        .orphan_caches
        .iter()
        .find(|o| o.kind == OrphanCacheKind::UntrackedDiskFile)
        .unwrap();
    assert_eq!(untracked.entry_count, 2);
    assert_eq!(untracked.size_bytes, 10);

    manager
        .clear_orphan_cache(&OrphanCacheKind::UntrackedDiskFile, &[])
        .await
        .unwrap();

    assert!(!msxt_file.exists());
    assert!(!temp_file.exists());
    assert!(!temp_dir.exists());
    assert!(wasmtime_cfg.exists());
}

#[rstest]
#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_report_tracks_thumbnails_directory() {
    let tmp = TempDir::new("moosync_cache_thumbnails_test").unwrap();
    let backend = Arc::new(MockCacheBackend::default());
    let manager = CacheManager::with_backend(tmp.path().to_path_buf(), backend);

    let thumb_dir = tmp.path().join("thumbnails");
    fs::create_dir_all(&thumb_dir).unwrap();
    fs::write(thumb_dir.join("abc123.png"), b"high").unwrap();
    fs::write(thumb_dir.join("abc123-low.png"), b"low").unwrap();

    let report = manager.get_cache_report(&[]).await.unwrap();

    let thumbnails_entry = report
        .app_caches
        .iter()
        .find(|c| c.category == CacheCategory::Thumbnails)
        .unwrap();
    assert_eq!(thumbnails_entry.entry_count, 2);
    assert_eq!(thumbnails_entry.size_bytes, 7);
    assert!(
        report
            .orphan_caches
            .iter()
            .all(|o| o.kind != OrphanCacheKind::UntrackedDiskFile)
    );
}

#[rstest]
#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_write_and_read_secure_roundtrip() {
    let tmp = TempDir::new("moosync_cache_secure_test").unwrap();
    let backend = Arc::new(MockCacheBackend::default());
    let crypto = Arc::new(XorMockCrypto(0x5A));
    let manager =
        CacheManager::with_crypto(tmp.path().to_path_buf(), Some(backend.clone()), crypto);
    let path = manager.audio_cache_dir().join("track.wv");
    let plaintext = b"widevine-license-headers";

    manager
        .write_secure(CacheCategory::AudioCache, "app", &path, plaintext)
        .unwrap();
    tokio::task::yield_now().await;
    let raw_on_disk = fs::read(&path).unwrap();
    let decrypted = manager.read_secure(&path).unwrap();
    let entries = backend.get_disk_cache_entries().await.unwrap();

    assert_ne!(raw_on_disk.as_slice(), plaintext);
    assert_eq!(decrypted.as_deref(), Some(plaintext.as_slice()));
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].category, "audio_cache");
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_read_secure_missing_returns_none() {
    let tmp = TempDir::new("moosync_cache_secure_missing").unwrap();
    let crypto = Arc::new(XorMockCrypto(0x5A));
    let manager = CacheManager::with_crypto(tmp.path().to_path_buf(), None, crypto);
    let path = manager.audio_cache_dir().join("missing.wv");

    let result = manager.read_secure(&path).unwrap();

    assert!(result.is_none());
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_remove_secure_deletes_existing_file() {
    let tmp = TempDir::new("moosync_cache_secure_remove").unwrap();
    let crypto = Arc::new(XorMockCrypto(0x5A));
    let manager = CacheManager::with_crypto(tmp.path().to_path_buf(), None, crypto);
    let path = manager.audio_cache_dir().join("remove.wv");
    manager
        .write_secure(CacheCategory::AudioCache, "app", &path, b"secret")
        .unwrap();

    manager.remove_secure(&path).unwrap();

    assert!(!path.exists());
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_remove_file_and_remove_secure_delete_db_record() {
    let tmp = TempDir::new("moosync_cache_remove_db").unwrap();
    let backend = Arc::new(MockCacheBackend::default());
    let crypto = Arc::new(XorMockCrypto(0x5A));
    let manager =
        CacheManager::with_crypto(tmp.path().to_path_buf(), Some(backend.clone()), crypto);
    let plain_path = manager.audio_cache_dir().join("track.part");
    let secure_path = manager.audio_cache_dir().join("track.wv");
    manager
        .write(CacheCategory::AudioCache, "app", &plain_path, b"audio")
        .unwrap();
    manager
        .write_secure(CacheCategory::AudioCache, "app", &secure_path, b"secret")
        .unwrap();
    tokio::task::yield_now().await;

    manager.remove_file(&plain_path).unwrap();
    manager.remove_secure(&secure_path).unwrap();
    tokio::task::yield_now().await;

    assert!(!plain_path.exists());
    assert!(!secure_path.exists());
    assert!(backend.get_disk_cache_entries().await.unwrap().is_empty());
}
