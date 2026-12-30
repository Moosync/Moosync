use std::{
    io::{Error as IoError, Result as IoResult},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::{
    Client, Response, StatusCode,
    header::{ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, RANGE, USER_AGENT},
};
use tokio::time::{Instant as TokioInstant, sleep_until};
use tracing::{debug, error, info, trace};
use types::{player::AudioCacheStatus, subscription::SubscriberList};

use super::downloader::{
    CacheDownloader, DEFAULT_USER_AGENT, META_PERSIST_INTERVAL_CHUNKS, SessionShared,
    finalize_completed_stream, is_grace_expired, record_fatal_error, write_chunk_blocking,
};

const MIN_SEEK_INTERRUPT_BYTES: u64 = 64 * 1024;
const MAX_SEEK_INTERRUPT_BYTES: u64 = 512 * 1024;
const UNMEASURED_FORWARD_SEEK_FLOOR_BYTES: u64 = 1024 * 1024;
const THROUGHPUT_MIN_SAMPLE_BYTES: u64 = 256 * 1024;
const MAX_CONSECUTIVE_FORWARD_INTERRUPTS: u8 = 2;
const DEFAULT_SEEK_TTFB_SECS: f64 = 0.300;
const MIN_EFFECTIVE_TTFB_SECS: f64 = 0.150;
const MAX_EFFECTIVE_TTFB_SECS: f64 = 1.000;
const THROUGHPUT_EWMA_ALPHA: f64 = 0.3;

#[derive(Debug, Default)]
pub(crate) struct ThroughputTracker {
    bytes_per_sec: Option<f64>,
    ttfb_secs: Option<f64>,
}

impl ThroughputTracker {
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new() -> Self { Self::default() }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn is_measured(&self) -> bool { self.bytes_per_sec.is_some() }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn record_ttfb(&mut self, elapsed: Duration) {
        if elapsed.is_zero() {
            return;
        }
        let sample = elapsed.as_secs_f64();
        self.ttfb_secs = Some(match self.ttfb_secs {
            Some(prev) => prev * (1.0 - THROUGHPUT_EWMA_ALPHA) + sample * THROUGHPUT_EWMA_ALPHA,
            None => sample,
        });
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn record_transfer(&mut self, bytes: u64, elapsed: Duration) {
        if bytes == 0 || elapsed.is_zero() {
            return;
        }
        let sample_bps = bytes as f64 / elapsed.as_secs_f64();
        self.bytes_per_sec = Some(match self.bytes_per_sec {
            Some(prev) => prev * (1.0 - THROUGHPUT_EWMA_ALPHA) + sample_bps * THROUGHPUT_EWMA_ALPHA,
            None => sample_bps,
        });
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn forward_seek_threshold_chunks(&self, chunk_size: usize) -> usize {
        if chunk_size == 0 {
            return 2;
        }
        let Some(bytes_per_sec) = self.bytes_per_sec else {
            return ((MIN_SEEK_INTERRUPT_BYTES as usize) / chunk_size).max(2);
        };
        let effective_ttfb = self
            .ttfb_secs
            .unwrap_or(DEFAULT_SEEK_TTFB_SECS)
            .clamp(MIN_EFFECTIVE_TTFB_SECS, MAX_EFFECTIVE_TTFB_SECS);
        let estimated_bytes = (bytes_per_sec * effective_ttfb).round().clamp(
            MIN_SEEK_INTERRUPT_BYTES as f64,
            MAX_SEEK_INTERRUPT_BYTES as f64,
        ) as u64;
        ((estimated_bytes as usize) / chunk_size).max(1)
    }
}

/// Default [`CacheDownloader`] for HTTP/HTTPS audio streams with Range support.
pub(crate) struct HttpCacheDownloader;

#[async_trait]
impl CacheDownloader for HttpCacheDownloader {
    #[tracing::instrument(level = "debug", skip_all)]
    fn can_download(&self, _url: &str) -> bool { true }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn download(
        &self,
        url: &str,
        cache_key: &str,
        _start_ms: u64,
        shared: &Arc<SessionShared>,
        on_status_changed: Option<SubscriberList<(String, AudioCacheStatus)>>,
    ) -> bool {
        run_http_downloader(url, cache_key, shared, on_status_changed).await;
        true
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
    InterruptedForForwardSeek,
    InterruptedForBackwardSeek,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SeekInterrupt {
    None,
    Forward,
    Backward,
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

/// Runs the default HTTP Range/sequential download loop until the file
/// completes, errors, or outlives its grace period.
#[tracing::instrument(level = "debug", skip_all)]
async fn run_http_downloader(
    url: &str,
    cache_key: &str,
    shared: &Arc<SessionShared>,
    on_status_changed: Option<SubscriberList<(String, AudioCacheStatus)>>,
) {
    let client = Client::new();
    let download_started = Instant::now();
    let mut grace_deadline: Option<TokioInstant> = None;
    let mut throughput = ThroughputTracker::new();
    let mut consecutive_forward_interrupts: u8 = 0;

    loop {
        if shared.cancel.load(Ordering::Relaxed) {
            break;
        }

        let Some(target) = next_download_target(shared) else {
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

        let allow_forward_interrupt =
            consecutive_forward_interrupts < MAX_CONSECUTIVE_FORWARD_INTERRUPTS;
        let download_fut = stream_from_offset(
            &client,
            url,
            start_offset,
            target.chunk_size,
            target.range_supported,
            shared,
            &mut throughput,
            allow_forward_interrupt,
        );

        let result = match grace_deadline {
            Some(deadline) => tokio::select! {
                res = download_fut => res,
                _ = sleep_until(deadline) => {
                    debug!("5s grace period elapsed mid-stream, stopping");
                    break;
                }
            },
            None => download_fut.await,
        };

        match result {
            Ok(StreamProgress::Completed) => {
                if finalize_completed_stream(shared, download_started) {
                    break;
                }
            }
            Ok(StreamProgress::InterruptedForForwardSeek) => {
                consecutive_forward_interrupts = consecutive_forward_interrupts.saturating_add(1);
            }
            Ok(StreamProgress::InterruptedForBackwardSeek) => {
                consecutive_forward_interrupts = 0;
            }
            Err(err) => {
                record_fatal_error(shared, url, &err);
                break;
            }
        }
    }

    let cache_state = shared.state.lock().unwrap();
    if let Err(err) = cache_state.store.persist_meta() {
        error!("Failed to persist HTTP cache meta: {:?}", err);
    }
    let is_complete = cache_state.store.meta.complete;
    drop(cache_state);
    shared.condvar.notify_all();
    if let Some(notifier) = on_status_changed {
        let status = if is_complete {
            AudioCacheStatus::Cached
        } else {
            AudioCacheStatus::None
        };
        notifier.emit((cache_key.to_string(), status));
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
pub(crate) fn should_interrupt_for_seek(
    shared: &Arc<SessionShared>,
    current_chunk_idx: usize,
    chunk_size: usize,
    throughput: &ThroughputTracker,
) -> bool {
    let cache_state = shared.state.lock().unwrap();
    if let Some(req_chunk) = cache_state.requested_chunk {
        let forward_threshold = throughput.forward_seek_threshold_chunks(chunk_size);
        let far_jump = req_chunk < current_chunk_idx
            || req_chunk > current_chunk_idx.saturating_add(forward_threshold);
        return cache_state.store.meta.range_supported && far_jump;
    }
    false
}

/// Classifies whether a waiting reader's requested chunk should interrupt the
/// active HTTP stream, deferring small forward jumps until throughput is
/// measured or after repeated forward interruptions.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn classify_seek_interrupt(
    shared: &Arc<SessionShared>,
    current_chunk_idx: usize,
    chunk_size: usize,
    throughput: &ThroughputTracker,
    allow_forward_interrupt: bool,
) -> SeekInterrupt {
    let req_chunk = shared.state.lock().unwrap().requested_chunk;
    let Some(req_chunk) = req_chunk else {
        return SeekInterrupt::None;
    };
    let is_backward = req_chunk < current_chunk_idx;
    if !is_backward {
        if !allow_forward_interrupt {
            return SeekInterrupt::None;
        }
        if !throughput.is_measured() {
            let floor_chunks =
                (UNMEASURED_FORWARD_SEEK_FLOOR_BYTES as usize / chunk_size.max(1)).max(2);
            if req_chunk <= current_chunk_idx.saturating_add(floor_chunks) {
                return SeekInterrupt::None;
            }
        }
    }
    if should_interrupt_for_seek(shared, current_chunk_idx, chunk_size, throughput) {
        if is_backward {
            SeekInterrupt::Backward
        } else {
            SeekInterrupt::Forward
        }
    } else {
        SeekInterrupt::None
    }
}

/// Drains every full `chunk_size` slice from `buffer` into the cache store.
#[tracing::instrument(level = "trace", skip_all)]
async fn flush_full_chunks(
    shared: &Arc<SessionShared>,
    buffer: &mut Vec<u8>,
    chunk_size: usize,
    current_chunk_idx: &mut usize,
    chunks_since_persist: &mut usize,
    stream_started: Instant,
    chunk_started: &mut Instant,
) -> IoResult<()> {
    while buffer.len() >= chunk_size {
        let chunk_data: Vec<u8> = buffer.drain(..chunk_size).collect();
        let data_len = chunk_data.len();
        *chunks_since_persist += 1;
        let persist = *chunks_since_persist >= META_PERSIST_INTERVAL_CHUNKS;
        if persist {
            *chunks_since_persist = 0;
        }
        write_chunk_blocking(shared, *current_chunk_idx, chunk_data, persist).await?;
        let chunk_elapsed_ms = chunk_started.elapsed().as_secs_f64() * 1000.0;
        if *current_chunk_idx == 0 {
            info!(
                chunk_idx = *current_chunk_idx,
                bytes = data_len,
                initial_chunk_ms = stream_started.elapsed().as_secs_f64() * 1000.0,
                "Audio cache initial chunk buffered"
            );
        }
        trace!(
            chunk_idx = *current_chunk_idx,
            bytes = data_len,
            chunk_elapsed_ms,
            "Audio cache chunk written"
        );
        *current_chunk_idx += 1;
        *chunk_started = Instant::now();
    }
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
    throughput: &mut ThroughputTracker,
    allow_forward_interrupt: bool,
) -> IoResult<StreamProgress> {
    let stream_started = Instant::now();
    let resp = send_range_request(client, url, start_offset, use_range).await?;
    throughput.record_ttfb(stream_started.elapsed());
    let actual_offset = apply_response_headers(&resp, start_offset, shared);

    let mut stream = resp.bytes_stream();
    let mut current_chunk_idx = (actual_offset / chunk_size as u64) as usize;
    let mut buffer = Vec::with_capacity(chunk_size);
    let mut chunks_since_persist = 0usize;
    let mut chunk_started = Instant::now();
    let mut net_bytes = 0u64;
    let mut net_elapsed = Duration::ZERO;

    loop {
        let read_started = Instant::now();
        tokio::select! {
            _ = shared.wake_bg.notified() => {
                match classify_seek_interrupt(
                    shared,
                    current_chunk_idx,
                    chunk_size,
                    throughput,
                    allow_forward_interrupt,
                ) {
                    SeekInterrupt::Forward => {
                        return Ok(StreamProgress::InterruptedForForwardSeek);
                    }
                    SeekInterrupt::Backward => {
                        return Ok(StreamProgress::InterruptedForBackwardSeek);
                    }
                    SeekInterrupt::None => {}
                }
            }
            item = stream.next() => {
                match item {
                    Some(Ok(bytes)) => {
                        net_elapsed += read_started.elapsed();
                        net_bytes += bytes.len() as u64;
                        if net_bytes >= THROUGHPUT_MIN_SAMPLE_BYTES {
                            throughput.record_transfer(net_bytes, net_elapsed);
                            net_bytes = 0;
                            net_elapsed = Duration::ZERO;
                        }
                        buffer.extend_from_slice(&bytes);
                        flush_full_chunks(
                            shared,
                            &mut buffer,
                            chunk_size,
                            &mut current_chunk_idx,
                            &mut chunks_since_persist,
                            stream_started,
                            &mut chunk_started,
                        )
                        .await?;
                    }
                    Some(Err(err)) => {
                        return Err(IoError::other(format!("Stream read error: {err}")));
                    }
                    None => {
                        if net_bytes >= THROUGHPUT_MIN_SAMPLE_BYTES {
                            throughput.record_transfer(net_bytes, net_elapsed);
                        }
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
