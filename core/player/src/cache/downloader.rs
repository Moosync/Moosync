use std::{
    io::{Error as IoError, Result as IoResult},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use cache::CacheManager;
use futures_util::StreamExt;
use reqwest::{
    Client, Response, StatusCode,
    header::{ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RANGE, USER_AGENT},
};
use tokio::sync::Notify;
use tracing::{Instrument, debug, error, info, trace};
use types::{player::AudioCacheStatus, subscription::SubscriberList};

use super::sparse_file::SparseCacheFile;

const GRACE_PERIOD_ON_DROP: Duration = Duration::from_secs(5);
const META_PERSIST_INTERVAL_CHUNKS: usize = 8;
const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64)";

/// Shared mutable download and cache state synchronized across readers and the
/// background task.
pub(crate) struct CacheState {
    pub(crate) store: SparseCacheFile,
    pub(crate) requested_chunk: Option<usize>,
    pub(crate) fatal_error: Option<String>,
    pub(crate) stream_eof: bool,
    pub(crate) active_readers: usize,
}

/// Synchronization primitives and cancellation handle for a background download
/// session.
pub(crate) struct SessionShared {
    pub(crate) state: Mutex<CacheState>,
    pub(crate) condvar: Condvar,
    pub(crate) wake_bg: Notify,
    pub(crate) cancel: AtomicBool,
}

/// Active handle to a background HTTP-to-disk cache download session.
pub struct ChunkCacheSession {
    pub(crate) shared: Arc<SessionShared>,
}

impl ChunkCacheSession {
    /// Opens or resumes caching `url` under `cache_key` and spawns the
    /// background downloader if incomplete.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn open(
        url: String,
        cache_manager: Arc<CacheManager>,
        cache_key: String,
        decryption_key_hash: Option<String>,
    ) -> IoResult<Self> {
        Self::open_with_notifier(url, cache_manager, cache_key, decryption_key_hash, None)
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
        on_status_changed: Option<SubscriberList<(String, AudioCacheStatus)>>,
    ) -> IoResult<Self> {
        let store =
            SparseCacheFile::open_or_create(cache_manager, &cache_key, decryption_key_hash)?;
        let already_complete = store.meta.complete;

        let shared = Arc::new(SessionShared {
            state: Mutex::new(CacheState {
                store,
                requested_chunk: None,
                fatal_error: None,
                stream_eof: already_complete,
                active_readers: 1,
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
            let shared_clone = Arc::clone(&shared);
            tokio::spawn(
                async move {
                    run_downloader(url, cache_key, shared_clone, on_status_changed).await;
                }
                .in_current_span(),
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

/// Extracts the total byte length from an HTTP `Content-Range` header (e.g.
/// `bytes 0-100/1024`).
#[tracing::instrument(level = "debug", skip_all)]
fn parse_content_range_total(header_val: &str) -> Option<u64> {
    let (_, total_part) = header_val.split_once('/')?;
    if total_part == "*" {
        return None;
    }
    total_part.trim().parse::<u64>().ok()
}

enum StreamProgress {
    Completed,
    InterruptedForSeek,
}

struct DownloadTarget {
    start_chunk: usize,
    chunk_size: usize,
    range_supported: bool,
    is_dropped: bool,
}

/// Picks the next missing or seek-requested chunk to download, or `None` if
/// already complete.
#[tracing::instrument(level = "debug", skip_all)]
fn next_download_target(shared: &SessionShared) -> Option<DownloadTarget> {
    let mut cache_state = shared.state.lock().unwrap();
    if cache_state.store.meta.check_complete() {
        if let Err(err) = cache_state.store.persist_meta() {
            error!("Failed to persist completed cache meta: {:?}", err);
        }
        shared.condvar.notify_all();
        return None;
    }

    let req = cache_state.requested_chunk.take();
    let start_chunk = match req {
        Some(idx) if !cache_state.store.meta.has_chunk(idx) => idx,
        _ => cache_state.store.meta.next_missing_from(0).unwrap_or(0),
    };
    Some(DownloadTarget {
        start_chunk,
        chunk_size: cache_state.store.meta.chunk_size as usize,
        range_supported: cache_state.store.meta.range_supported,
        is_dropped: cache_state.active_readers == 0,
    })
}

/// Updates the 5-second drop grace deadline and returns `true` once it has
/// expired.
#[tracing::instrument(level = "debug", skip_all)]
fn is_grace_expired(is_dropped: bool, grace_deadline: &mut Option<tokio::time::Instant>) -> bool {
    if !is_dropped {
        *grace_deadline = None;
        return false;
    }
    let deadline =
        *grace_deadline.get_or_insert_with(|| tokio::time::Instant::now() + GRACE_PERIOD_ON_DROP);
    if tokio::time::Instant::now() >= deadline {
        debug!("5s grace period expired, stopping background audio cache");
        return true;
    }
    false
}

/// Records stream completion, persists `.meta`, and returns `true` when all
/// chunks are cached.
#[tracing::instrument(level = "debug", skip_all)]
fn finalize_completed_stream(shared: &SessionShared, download_started: Instant) -> bool {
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
fn record_fatal_error(shared: &SessionShared, url: &str, err: &IoError) {
    error!("Audio cache download error for {}: {}", url, err);
    let mut cache_state = shared.state.lock().unwrap();
    cache_state.fatal_error = Some(err.to_string());
    let _ = cache_state.store.persist_meta();
    shared.condvar.notify_all();
}

/// Runs the background download loop until the file completes, errors, or
/// outlives its grace period.
#[tracing::instrument(level = "debug", skip_all)]
async fn run_downloader(
    url: String,
    cache_key: String,
    shared: Arc<SessionShared>,
    on_status_changed: Option<SubscriberList<(String, AudioCacheStatus)>>,
) {
    let client = Client::new();
    let download_started = Instant::now();
    let mut grace_deadline: Option<tokio::time::Instant> = None;

    loop {
        if shared.cancel.load(Ordering::Relaxed) {
            break;
        }

        let Some(target) = next_download_target(&shared) else {
            break;
        };
        if is_grace_expired(target.is_dropped, &mut grace_deadline) {
            break;
        }

        let start_offset = if target.range_supported {
            (target.start_chunk as u64) * (target.chunk_size as u64)
        } else {
            0
        };

        let download_fut = stream_from_offset(
            &client,
            &url,
            start_offset,
            target.chunk_size,
            target.range_supported,
            &shared,
        );

        let result = match grace_deadline {
            Some(deadline) => tokio::select! {
                res = download_fut => res,
                _ = tokio::time::sleep_until(deadline) => {
                    debug!("5s grace period elapsed mid-stream, stopping");
                    break;
                }
            },
            None => download_fut.await,
        };

        match result {
            Ok(StreamProgress::Completed) => {
                if finalize_completed_stream(&shared, download_started) {
                    break;
                }
            }
            Ok(StreamProgress::InterruptedForSeek) => {}
            Err(err) => {
                record_fatal_error(&shared, &url, &err);
                break;
            }
        }
    }

    let cache_state = shared.state.lock().unwrap();
    let _ = cache_state.store.persist_meta();
    let is_complete = cache_state.store.meta.complete;
    drop(cache_state);
    shared.condvar.notify_all();
    if let Some(notifier) = on_status_changed {
        let status = if is_complete {
            AudioCacheStatus::Cached
        } else {
            AudioCacheStatus::None
        };
        notifier.emit((cache_key, status));
    }
}

/// Sends an HTTP GET request for `url`, adding a `Range` header when
/// `use_range` is enabled.
#[tracing::instrument(level = "debug", skip_all)]
async fn send_range_request(
    client: &Client,
    url: &str,
    start_offset: u64,
    use_range: bool,
) -> IoResult<Response> {
    let mut req = client.get(url).header(USER_AGENT, DEFAULT_USER_AGENT);
    if use_range {
        req = req.header(RANGE, format!("bytes={start_offset}-"));
    }

    let resp = req
        .send()
        .await
        .map_err(|err| IoError::other(format!("HTTP request failed: {err}")))?;

    info!(
        "Audio cache HTTP response: status={}, content_length={:?}, accept_ranges={:?}, content_type={:?}",
        resp.status(),
        resp.headers().get(CONTENT_LENGTH),
        resp.headers().get(ACCEPT_RANGES),
        resp.headers().get(CONTENT_TYPE),
    );

    if !resp.status().is_success() {
        return Err(IoError::other(format!("HTTP status {}", resp.status())));
    }
    Ok(resp)
}

/// Updates cached total size, range support, and content type from HTTP
/// response headers.
#[tracing::instrument(level = "debug", skip_all)]
fn apply_response_headers(resp: &Response, start_offset: u64, shared: &Arc<SessionShared>) -> u64 {
    let status = resp.status();
    let header_str = |name| resp.headers().get(name).and_then(|v| v.to_str().ok());
    let accept_ranges = header_str(ACCEPT_RANGES).map(|s| s.eq_ignore_ascii_case("bytes"));
    let content_type = header_str(CONTENT_TYPE).map(ToOwned::to_owned);
    let content_length = header_str(CONTENT_LENGTH).and_then(|s| s.parse::<u64>().ok());
    let total_from_range = header_str(CONTENT_RANGE).and_then(parse_content_range_total);

    let mut actual_offset = start_offset;
    let mut cache_state = shared.state.lock().unwrap();
    if let Some(total) = total_from_range {
        cache_state.store.meta.total_size = Some(total);
    }

    if status == StatusCode::OK {
        if start_offset > 0 || accept_ranges == Some(false) {
            cache_state.store.meta.range_supported = false;
        }
        if start_offset > 0 {
            actual_offset = 0;
        }
        if total_from_range.is_none()
            && actual_offset == 0
            && let Some(len) = content_length
        {
            cache_state.store.meta.total_size = Some(len);
        }
    }
    if cache_state.store.meta.content_type.is_none() {
        cache_state.store.meta.content_type = content_type;
    }
    shared.condvar.notify_all();
    actual_offset
}

/// Returns `true` when a waiting reader requested a chunk far enough away to
/// warrant a new range request.
#[tracing::instrument(level = "debug", skip_all)]
fn should_interrupt_for_seek(shared: &Arc<SessionShared>, current_chunk_idx: usize) -> bool {
    let cache_state = shared.state.lock().unwrap();
    if let Some(req_chunk) = cache_state.requested_chunk {
        let far_jump = req_chunk < current_chunk_idx || req_chunk > current_chunk_idx + 2;
        return cache_state.store.meta.range_supported && far_jump;
    }
    false
}

/// Writes a single downloaded chunk to `.part` on a blocking thread and wakes
/// waiting readers.
#[tracing::instrument(level = "debug", skip_all)]
async fn write_chunk_blocking(
    shared: &Arc<SessionShared>,
    chunk_idx: usize,
    data: Vec<u8>,
    persist: bool,
) -> IoResult<()> {
    let data_len = data.len();
    let write_started = Instant::now();
    let shared_clone = Arc::clone(shared);
    tokio::task::spawn_blocking(move || {
        let mut cache_state = shared_clone.state.lock().unwrap();
        cache_state.store.write_chunk(chunk_idx, &data)?;
        if persist {
            let _ = cache_state.store.persist_meta();
        }
        shared_clone.condvar.notify_all();
        Ok::<(), IoError>(())
    })
    .await
    .map_err(IoError::other)??;

    trace!(
        chunk_idx,
        bytes = data_len,
        write_ms = write_started.elapsed().as_secs_f64() * 1000.0,
        "Audio cache chunk persisted"
    );
    Ok(())
}

/// Streams HTTP response bytes from `start_offset`, flushing chunks to disk
/// until EOF or seek interruption.
#[tracing::instrument(level = "debug", skip_all)]
async fn stream_from_offset(
    client: &Client,
    url: &str,
    start_offset: u64,
    chunk_size: usize,
    use_range: bool,
    shared: &Arc<SessionShared>,
) -> IoResult<StreamProgress> {
    let stream_started = Instant::now();
    let resp = send_range_request(client, url, start_offset, use_range).await?;
    let actual_offset = apply_response_headers(&resp, start_offset, shared);

    let mut stream = resp.bytes_stream();
    let mut current_chunk_idx = (actual_offset / chunk_size as u64) as usize;
    let mut buffer = Vec::with_capacity(chunk_size);
    let mut chunks_since_persist = 0usize;
    let mut chunk_started = Instant::now();

    loop {
        tokio::select! {
            _ = shared.wake_bg.notified() => {
                if should_interrupt_for_seek(shared, current_chunk_idx) {
                    return Ok(StreamProgress::InterruptedForSeek);
                }
            }
            item = stream.next() => {
                match item {
                    Some(Ok(bytes)) => {
                        buffer.extend_from_slice(&bytes);
                        while buffer.len() >= chunk_size {
                            let chunk_data: Vec<u8> = buffer.drain(..chunk_size).collect();
                            let data_len = chunk_data.len();
                            chunks_since_persist += 1;
                            let persist = chunks_since_persist >= META_PERSIST_INTERVAL_CHUNKS;
                            if persist {
                                chunks_since_persist = 0;
                            }
                            write_chunk_blocking(shared, current_chunk_idx, chunk_data, persist).await?;
                            let chunk_elapsed_ms = chunk_started.elapsed().as_secs_f64() * 1000.0;
                            if current_chunk_idx == 0 {
                                info!(
                                    chunk_idx = current_chunk_idx,
                                    bytes = data_len,
                                    initial_chunk_ms = stream_started.elapsed().as_secs_f64() * 1000.0,
                                    "Audio cache initial chunk buffered"
                                );
                            }
                            trace!(
                                chunk_idx = current_chunk_idx,
                                bytes = data_len,
                                chunk_elapsed_ms,
                                "Audio cache chunk written"
                            );
                            current_chunk_idx += 1;
                            chunk_started = Instant::now();
                        }
                    }
                    Some(Err(err)) => {
                        return Err(IoError::other(format!("Stream read error: {err}")));
                    }
                    None => {
                        if !buffer.is_empty() {
                            let data_len = buffer.len();
                            write_chunk_blocking(shared, current_chunk_idx, buffer, false).await?;
                            trace!(
                                chunk_idx = current_chunk_idx,
                                bytes = data_len,
                                chunk_elapsed_ms = chunk_started.elapsed().as_secs_f64() * 1000.0,
                                "Audio cache chunk written"
                            );
                        }
                        return Ok(StreamProgress::Completed);
                    }
                }
            }
        }
    }
}
