use std::{
    io::{Error as IoError, Result as IoResult},
    sync::{Arc, Condvar, Mutex, atomic::AtomicBool},
    thread::Builder as ThreadBuilder,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use cache::CacheManager;
use tokio::{
    runtime::{Builder as RuntimeBuilder, Handle, RuntimeFlavor},
    sync::Notify,
    time::Instant as TokioInstant,
};
use tracing::{Instrument, debug, error, info, trace};
use types::{player::AudioCacheStatus, subscription::SubscriberList};

use super::{
    dash::DashCacheDownloader, hls::HlsCacheDownloader, http::HttpCacheDownloader,
    sabr::SabrCacheDownloader, sparse_file::SparseCacheFile,
};

const GRACE_PERIOD_ON_DROP: Duration = Duration::from_secs(5);
pub(super) const META_PERSIST_INTERVAL_CHUNKS: usize = 8;
pub(super) const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64)";

/// Protocol-specific audio cache downloader registered in [`DOWNLOADERS`].
///
/// # Example
/// ```ignore
/// #[async_trait]
/// impl CacheDownloader for MyDownloader {
///     fn can_download(&self, url: &str) -> bool { url.starts_with("myscheme://") }
///     async fn download(
///         &self,
///         url: &str,
///         cache_key: &str,
///         shared: &Arc<SessionShared>,
///         on_status_changed: Option<SubscriberList<(String, AudioCacheStatus)>>,
///     ) -> bool { true }
/// }
/// ```
#[async_trait]
pub(crate) trait CacheDownloader: Send + Sync {
    /// Returns `true` when this downloader supports `url`.
    fn can_download(&self, url: &str) -> bool;

    /// Validates `url` synchronously before opening a stream session.
    #[tracing::instrument(level = "trace", skip_all)]
    fn validate(&self, _url: &str) -> IoResult<()> { Ok(()) }

    /// Returns `true` when readers may byte-seek the sparse cache file before
    /// `total_size` is known.
    #[tracing::instrument(level = "trace", skip_all)]
    fn seekable_while_downloading(&self) -> bool { true }

    /// Downloads `url` into `shared` starting at `start_ms` (for time-based
    /// protocols). Returns `true` if handled, or `false` to fall through to
    /// the next matching downloader.
    async fn download(
        &self,
        url: &str,
        cache_key: &str,
        start_ms: u64,
        shared: &Arc<SessionShared>,
        on_status_changed: Option<SubscriberList<(String, AudioCacheStatus)>>,
    ) -> bool;
}

const DOWNLOADERS: [&dyn CacheDownloader; 4] = [
    &SabrCacheDownloader,
    &DashCacheDownloader,
    &HlsCacheDownloader,
    &HttpCacheDownloader,
];

#[tracing::instrument(level = "debug", skip_all)]
fn validate_download_url(url: &str) -> IoResult<()> {
    for downloader in DOWNLOADERS {
        if downloader.can_download(url) {
            return downloader.validate(url);
        }
    }
    Ok(())
}

#[tracing::instrument(level = "debug", skip_all)]
fn is_seekable_while_downloading(url: &str) -> bool {
    for downloader in DOWNLOADERS {
        if downloader.can_download(url) {
            return downloader.seekable_while_downloading();
        }
    }
    true
}

/// Shared mutable download and cache state synchronized across readers and the
/// background task.
pub(crate) struct CacheState {
    pub(crate) store: SparseCacheFile,
    pub(crate) requested_chunk: Option<usize>,
    pub(crate) fatal_error: Option<String>,
    pub(crate) stream_eof: bool,
    pub(crate) active_readers: usize,
    pub(crate) seekable_while_downloading: bool,
    pub(crate) allow_encrypted: bool,
}

/// Synchronization primitives and cancellation handle for a background download
/// session.
pub(crate) struct SessionShared {
    pub(crate) state: Mutex<CacheState>,
    pub(crate) condvar: Condvar,
    pub(crate) wake_bg: Notify,
    pub(crate) cancel: AtomicBool,
}

/// Active handle to a background audio cache download session.
pub struct ChunkCacheSession {
    pub(crate) shared: Arc<SessionShared>,
}

#[tracing::instrument(level = "debug", skip_all)]
fn spawn_downloader_task(
    url: String,
    cache_key: String,
    start_ms: u64,
    shared: Arc<SessionShared>,
    on_status_changed: Option<SubscriberList<(String, AudioCacheStatus)>>,
    use_dedicated_thread: bool,
) {
    if !use_dedicated_thread
        && let Ok(handle) = Handle::try_current()
        && handle.runtime_flavor() == RuntimeFlavor::MultiThread
    {
        handle.spawn(
            async move {
                run_downloader(url, cache_key, start_ms, shared, on_status_changed).await;
            }
            .in_current_span(),
        );
        return;
    }

    let spawn_res = ThreadBuilder::new()
        .name("audio-cache-dl".to_string())
        .spawn(
            move || match RuntimeBuilder::new_current_thread().enable_all().build() {
                Ok(runtime) => {
                    runtime.block_on(run_downloader(
                        url,
                        cache_key,
                        start_ms,
                        shared,
                        on_status_changed,
                    ));
                }
                Err(err) => {
                    record_fatal_error(&shared, &url, &IoError::other(err.to_string()));
                }
            },
        );

    if let Err(err) = spawn_res {
        error!("Failed to spawn audio cache downloader thread: {:?}", err);
    }
}

impl ChunkCacheSession {
    /// Opens an ephemeral in-memory session (zero disk I/O) starting at
    /// `start_ms`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn open_in_memory(
        url: String,
        start_ms: u64,
        decryption_key_hash: Option<String>,
        allow_encrypted: bool,
    ) -> IoResult<Self> {
        validate_download_url(&url)?;
        let allow_encrypted = allow_encrypted || decryption_key_hash.is_some();
        let store = SparseCacheFile::in_memory_with_key(decryption_key_hash);
        let seekable_while_downloading = is_seekable_while_downloading(&url);
        let shared = Arc::new(SessionShared {
            state: Mutex::new(CacheState {
                store,
                requested_chunk: None,
                fatal_error: None,
                stream_eof: false,
                active_readers: 1,
                seekable_while_downloading,
                allow_encrypted,
            }),
            condvar: Condvar::new(),
            wake_bg: Notify::new(),
            cancel: AtomicBool::new(false),
        });

        let use_dedicated_thread = start_ms > 0;
        spawn_downloader_task(
            url.clone(),
            url,
            start_ms,
            Arc::clone(&shared),
            None,
            use_dedicated_thread,
        );
        Ok(Self { shared })
    }
    /// Opens or resumes caching `url` under `cache_key` and spawns the
    /// background downloader if incomplete.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn open(
        url: String,
        cache_manager: Arc<CacheManager>,
        cache_key: String,
        decryption_key_hash: Option<String>,
    ) -> IoResult<Self> {
        Self::open_with_notifier(
            url,
            cache_manager,
            cache_key,
            decryption_key_hash,
            false,
            None,
        )
    }

    /// Opens or resumes caching `url` under `cache_key`, spawning the
    /// background downloader if incomplete and notifying `on_status_changed` on
    /// transitions.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn open_with_notifier(
        url: String,
        cache_manager: Arc<CacheManager>,
        cache_key: String,
        decryption_key_hash: Option<String>,
        allow_encrypted: bool,
        on_status_changed: Option<SubscriberList<(String, AudioCacheStatus)>>,
    ) -> IoResult<Self> {
        validate_download_url(&url)?;
        let allow_encrypted = allow_encrypted || decryption_key_hash.is_some();
        let store =
            SparseCacheFile::open_or_create(cache_manager, &cache_key, decryption_key_hash)?;
        let already_complete = store.meta.complete;
        let seekable_while_downloading = is_seekable_while_downloading(&url);

        let shared = Arc::new(SessionShared {
            state: Mutex::new(CacheState {
                store,
                requested_chunk: None,
                fatal_error: None,
                stream_eof: already_complete,
                active_readers: 1,
                seekable_while_downloading,
                allow_encrypted,
            }),
            condvar: Condvar::new(),
            wake_bg: Notify::new(),
            cancel: AtomicBool::new(false),
        });

        if already_complete {
            if let Some(ref notifier) = on_status_changed {
                notifier.emit((cache_key, AudioCacheStatus::Cached));
            }
        } else {
            if let Some(ref notifier) = on_status_changed {
                notifier.emit((cache_key.clone(), AudioCacheStatus::Downloading));
            }
            spawn_downloader_task(
                url,
                cache_key,
                0,
                Arc::clone(&shared),
                on_status_changed,
                false,
            );
        }

        Ok(Self { shared })
    }

    /// Attaches an additional reader to an existing session unless it has
    /// already failed.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn attach(shared: Arc<SessionShared>) -> Option<Self> {
        {
            let mut cache_state = shared.state.lock().unwrap();
            if cache_state.fatal_error.is_some() {
                return None;
            }
            cache_state.active_readers += 1;
        }
        shared.wake_bg.notify_one();
        Some(Self { shared })
    }
}

impl Drop for ChunkCacheSession {
    fn drop(&mut self) {
        let mut cache_state = self.shared.state.lock().unwrap();
        cache_state.active_readers = cache_state.active_readers.saturating_sub(1);
        if cache_state.active_readers == 0
            && let Err(err) = cache_state.store.persist_meta()
        {
            error!("Failed to persist audio cache meta on drop: {:?}", err);
        }
        self.shared.wake_bg.notify_one();
    }
}

/// Updates the 5-second drop grace deadline and returns `true` once it has
/// expired.
#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn is_grace_expired(
    is_dropped: bool,
    grace_deadline: &mut Option<TokioInstant>,
) -> bool {
    if !is_dropped {
        *grace_deadline = None;
        return false;
    }
    let deadline =
        *grace_deadline.get_or_insert_with(|| TokioInstant::now() + GRACE_PERIOD_ON_DROP);
    if TokioInstant::now() >= deadline {
        debug!("5s grace period expired, stopping background audio cache");
        return true;
    }
    false
}

/// Records stream completion, persists `.meta`, and returns `true` when all
/// chunks are cached.
#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn finalize_completed_stream(shared: &SessionShared, download_started: Instant) -> bool {
    let mut cache_state = shared.state.lock().unwrap();
    if cache_state.store.meta.total_size.is_none()
        && let Ok(len) = cache_state.store.file_len()
    {
        cache_state.store.meta.total_size = Some(len);
    }
    cache_state.store.meta.check_complete();
    if cache_state.store.meta.complete {
        info!(
            total_bytes = cache_state.store.meta.total_size.unwrap_or(0),
            total_elapsed_ms = download_started.elapsed().as_secs_f64() * 1000.0,
            "Audio cache download complete"
        );
    }
    if let Err(err) = cache_state.store.persist_meta() {
        error!("Failed to persist meta after stream completion: {:?}", err);
    }
    cache_state.stream_eof = true;
    shared.condvar.notify_all();
    cache_state.store.meta.complete || cache_state.store.meta.next_missing_from(0).is_none()
}

/// Records a fatal download error, persists `.meta`, and wakes any waiting
/// readers.
#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn record_fatal_error(shared: &SessionShared, url: &str, err: &IoError) {
    error!("Audio cache download error for {}: {}", url, err);
    let mut cache_state = shared.state.lock().unwrap();
    cache_state.fatal_error = Some(err.to_string());
    let _ = cache_state.store.persist_meta();
    shared.condvar.notify_all();
}

/// Dispatches `url` to the first matching [`CacheDownloader`] that handles it.
#[tracing::instrument(level = "debug", skip_all)]
async fn run_downloader(
    url: String,
    cache_key: String,
    start_ms: u64,
    shared: Arc<SessionShared>,
    on_status_changed: Option<SubscriberList<(String, AudioCacheStatus)>>,
) {
    for downloader in DOWNLOADERS {
        if downloader.can_download(&url)
            && downloader
                .download(
                    &url,
                    &cache_key,
                    start_ms,
                    &shared,
                    on_status_changed.clone(),
                )
                .await
        {
            return;
        }
    }
}

/// Stores a single downloaded chunk (zero-copy in memory mode, blocking write
/// in disk mode) and wakes waiting readers.
#[tracing::instrument(level = "debug", skip_all)]
pub(super) async fn write_chunk_blocking(
    shared: &Arc<SessionShared>,
    chunk_idx: usize,
    data: Vec<u8>,
    persist: bool,
) -> IoResult<()> {
    let data_len = data.len();
    let data = Arc::new(data);
    let write_started = Instant::now();

    let is_in_memory = shared.state.lock().unwrap().store.is_in_memory();
    if is_in_memory {
        let mut cache_state = shared.state.lock().unwrap();
        cache_state.store.write_chunk_arc(chunk_idx, data)?;
        shared.condvar.notify_all();
    } else {
        let shared_clone = Arc::clone(shared);
        tokio::task::spawn_blocking(move || {
            let mut cache_state = shared_clone.state.lock().unwrap();
            cache_state.store.write_chunk_arc(chunk_idx, data)?;
            if persist {
                let _ = cache_state.store.persist_meta();
            }
            shared_clone.condvar.notify_all();
            Ok::<(), IoError>(())
        })
        .await
        .map_err(IoError::other)??;
    }

    trace!(
        chunk_idx,
        bytes = data_len,
        write_ms = write_started.elapsed().as_secs_f64() * 1000.0,
        "Audio cache chunk persisted"
    );
    Ok(())
}
