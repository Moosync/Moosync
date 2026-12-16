use std::{
    fmt::Write as FmtWrite,
    fs::{self, File},
    io::{Error as IoError, Read, Result as IoResult, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use cache::{CacheCategory, CacheManager};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::warn;

pub const DEFAULT_CHUNK_SIZE: usize = 32 * 1024;
const AUDIO_CACHE_OWNER: &str = "app";

/// Persistent metadata describing downloaded chunks and stream properties for a
/// cached track.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkMeta {
    pub total_size: Option<u64>,
    pub chunk_size: u32,
    pub bitmap: Vec<u8>,
    pub complete: bool,
    pub range_supported: bool,
    pub decryption_key_hash: Option<String>,
    pub content_type: Option<String>,
}

impl ChunkMeta {
    /// Creates empty metadata for a new cache entry with the given chunk size
    /// and key hash.
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(chunk_size: u32, decryption_key_hash: Option<String>) -> Self {
        Self {
            total_size: None,
            chunk_size,
            bitmap: Vec::new(),
            complete: false,
            range_supported: true,
            decryption_key_hash,
            content_type: None,
        }
    }

    /// Returns the total number of chunks when `total_size` is known.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn total_chunks(&self) -> Option<usize> {
        let total = self.total_size?;
        let chunk = u64::from(self.chunk_size.max(1));
        Some(total.div_ceil(chunk) as usize)
    }

    /// Grows the chunk bitmap so `chunk_idx` has a backing bit.
    #[tracing::instrument(level = "trace", skip_all)]
    fn ensure_bitmap_len(&mut self, chunk_idx: usize) {
        let needed_bytes = (chunk_idx / 8) + 1;
        if self.bitmap.len() < needed_bytes {
            self.bitmap.resize(needed_bytes, 0);
        }
    }

    /// Returns `true` if `chunk_idx` has already been written to disk.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn has_chunk(&self, chunk_idx: usize) -> bool {
        let byte_idx = chunk_idx / 8;
        let bit_idx = chunk_idx % 8;
        self.bitmap
            .get(byte_idx)
            .is_some_and(|b| (b & (1 << bit_idx)) != 0)
    }

    /// Marks `chunk_idx` as present in the chunk bitmap.
    #[tracing::instrument(level = "trace", skip_all)]
    fn mark_chunk(&mut self, chunk_idx: usize) {
        self.ensure_bitmap_len(chunk_idx);
        let byte_idx = chunk_idx / 8;
        let bit_idx = chunk_idx % 8;
        self.bitmap[byte_idx] |= 1 << bit_idx;
    }

    /// Updates and returns `complete` once all chunks up to `total_size` are
    /// present.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn check_complete(&mut self) -> bool {
        let Some(total_chunks) = self.total_chunks() else {
            return false;
        };
        if total_chunks == 0 {
            self.complete = true;
            return true;
        }
        let all_present = (0..total_chunks).all(|idx| self.has_chunk(idx));
        self.complete = all_present;
        all_present
    }

    /// Finds the next missing chunk index at or after `start_chunk`, wrapping
    /// around to `0`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn next_missing_from(&self, start_chunk: usize) -> Option<usize> {
        let total = self.total_chunks()?;
        if total == 0 {
            return None;
        }
        let start = start_chunk.min(total.saturating_sub(1));
        for idx in start..total {
            if !self.has_chunk(idx) {
                return Some(idx);
            }
        }
        for idx in 0..start {
            if !self.has_chunk(idx) {
                return Some(idx);
            }
        }
        None
    }
}

/// Computes the lowercase hex SHA-256 digest used for cache filenames and key
/// hashes.
#[tracing::instrument(level = "debug", skip_all)]
pub fn hash_key(raw: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Loads persisted metadata if valid for `decryption_key_hash`, otherwise
/// resets `.part`.
#[tracing::instrument(level = "debug", skip_all)]
fn load_or_reset_meta(
    meta_path: &Path,
    part_path: &Path,
    safe_name: &str,
    decryption_key_hash: Option<String>,
) -> ChunkMeta {
    let Ok(bytes) = fs::read(meta_path) else {
        return ChunkMeta::new(DEFAULT_CHUNK_SIZE as u32, decryption_key_hash);
    };
    match serde_json::from_slice::<ChunkMeta>(&bytes) {
        Ok(parsed) if parsed.decryption_key_hash == decryption_key_hash => parsed,
        Ok(_) => {
            warn!("Cache decryption key mismatch for {}, resetting", safe_name);
            let _ = fs::remove_file(part_path);
            ChunkMeta::new(DEFAULT_CHUNK_SIZE as u32, decryption_key_hash)
        }
        Err(err) => {
            warn!("Corrupt cache meta {:?}: {:?}", meta_path, err);
            let _ = fs::remove_file(part_path);
            ChunkMeta::new(DEFAULT_CHUNK_SIZE as u32, decryption_key_hash)
        }
    }
}

/// Sparse `.part` file paired with `.meta` chunk tracking, registered with
/// [`CacheManager`].
pub struct SparseCacheFile {
    cache_manager: Arc<CacheManager>,
    part_path: PathBuf,
    meta_path: PathBuf,
    file: File,
    pub(crate) meta: ChunkMeta,
}

impl std::fmt::Debug for SparseCacheFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SparseCacheFile")
            .field("part_path", &self.part_path)
            .field("meta_path", &self.meta_path)
            .finish_non_exhaustive()
    }
}

impl SparseCacheFile {
    /// Opens or creates the `.part` and `.meta` files for `cache_key` in
    /// `audio_cache`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn open_or_create(
        cache_manager: Arc<CacheManager>,
        cache_key: &str,
        decryption_key_hash: Option<String>,
    ) -> IoResult<Self> {
        let audio_dir = cache_manager.audio_cache_dir();
        cache_manager
            .ensure_dir(&audio_dir)
            .map_err(IoError::other)?;

        let safe_name = hash_key(cache_key);
        let part_path = audio_dir.join(format!("{safe_name}.part"));
        let meta_path = audio_dir.join(format!("{safe_name}.meta"));
        let mut meta = load_or_reset_meta(&meta_path, &part_path, &safe_name, decryption_key_hash);

        if !part_path.exists() && !meta.bitmap.is_empty() {
            meta.bitmap.clear();
            meta.complete = false;
        }

        let file = cache_manager
            .open_read_write(CacheCategory::AudioCache, AUDIO_CACHE_OWNER, &part_path)
            .map_err(IoError::other)?;

        Ok(Self {
            cache_manager,
            part_path,
            meta_path,
            file,
            meta,
        })
    }

    /// Returns `true` when `.part` and `.meta` exist on disk, match
    /// `decryption_key_hash`, and `meta.complete` is `true`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_complete(
        cache_manager: &CacheManager,
        cache_key: &str,
        decryption_key_hash: Option<&str>,
    ) -> bool {
        let audio_dir = cache_manager.audio_cache_dir();
        let safe_name = hash_key(cache_key);
        let part_path = audio_dir.join(format!("{safe_name}.part"));
        if !part_path.exists() {
            return false;
        }
        let meta_path = audio_dir.join(format!("{safe_name}.meta"));
        let Ok(bytes) = fs::read(&meta_path) else {
            return false;
        };
        let Ok(parsed) = serde_json::from_slice::<ChunkMeta>(&bytes) else {
            return false;
        };
        parsed.complete && parsed.decryption_key_hash.as_deref() == decryption_key_hash
    }

    /// Writes `.meta` to disk and syncs the `.part` entry in [`CacheManager`].
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn persist_meta(&self) -> IoResult<()> {
        let serialized = serde_json::to_vec(&self.meta).map_err(IoError::other)?;
        self.cache_manager
            .write(
                CacheCategory::AudioCache,
                AUDIO_CACHE_OWNER,
                &self.meta_path,
                &serialized,
            )
            .map_err(IoError::other)?;
        self.cache_manager.sync_file_record(
            CacheCategory::AudioCache,
            AUDIO_CACHE_OWNER,
            &self.part_path,
        );
        Ok(())
    }

    /// Writes `data` at `chunk_idx`'s byte offset and marks the chunk present
    /// in the bitmap.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn write_chunk(&mut self, chunk_idx: usize, data: &[u8]) -> IoResult<()> {
        let offset = (chunk_idx as u64) * u64::from(self.meta.chunk_size);
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.write_all(data)?;
        self.meta.mark_chunk(chunk_idx);
        Ok(())
    }

    /// Reads bytes from `.part` starting at `offset` into `buf`.
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> IoResult<usize> {
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.read(buf)
    }

    /// Returns the current physical length of the `.part` file on disk.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn file_len(&self) -> IoResult<u64> { Ok(self.file.metadata()?.len()) }
}
