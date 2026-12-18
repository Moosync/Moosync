use std::{
    io::{Error as IoError, Result as IoResult},
    mem::take,
    sync::{Arc, atomic::Ordering},
    time::Instant,
};

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::{Client, header::USER_AGENT};
use tokio::time::Instant as TokioInstant;
use tracing::{debug, error, info, warn};
use types::{player::AudioCacheStatus, subscription::SubscriberList};
use url::Url;

use super::downloader::{
    CacheDownloader, DEFAULT_USER_AGENT, META_PERSIST_INTERVAL_CHUNKS, SessionShared,
    finalize_completed_stream, is_grace_expired, record_fatal_error, write_chunk_blocking,
};

/// Returns `true` when `url` points to an HLS `.m3u8` playlist path.
///
/// # Example
/// ```ignore
/// assert!(is_hls_url("https://example.com/playlist/index.m3u8?sig=1"));
/// assert!(!is_hls_url("https://example.com/audio.mp3"));
/// ```
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn is_hls_url(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    parsed.path().to_ascii_lowercase().ends_with(".m3u8")
}

/// Parses a plain VOD HLS media playlist into resolved segment URLs.
///
/// Returns `None` for master playlists, live playlists (without
/// `#EXT-X-ENDLIST`), encrypted playlists (`#EXT-X-KEY`), or fMP4 init
/// playlists (`#EXT-X-MAP`).
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn parse_vod_segments(playlist_url: &str, body: &str) -> Option<Vec<String>> {
    let base_url = Url::parse(playlist_url).ok()?;
    let mut has_header = false;
    let mut has_endlist = false;
    let mut segments = Vec::new();

    for raw_line in body.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            // Skip blank lines in playlist.
        } else if line == "#EXTM3U" {
            has_header = true;
        } else if line == "#EXT-X-ENDLIST" {
            has_endlist = true;
        } else if line.starts_with("#EXT-X-STREAM-INF")
            || line.starts_with("#EXT-X-KEY")
            || line.starts_with("#EXT-X-MAP")
        {
            return None;
        } else if !line.starts_with('#') {
            let resolved = base_url.join(line).ok()?;
            segments.push(resolved.into());
        }
    }

    if !has_header || !has_endlist || segments.is_empty() {
        return None;
    }

    Some(segments)
}

struct HlsChunkWriter {
    shared: Arc<SessionShared>,
    chunk_size: usize,
    next_chunk_idx: usize,
    pending: Vec<u8>,
    chunks_since_persist: usize,
}

impl HlsChunkWriter {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(shared: Arc<SessionShared>, chunk_size: usize) -> Self {
        Self {
            shared,
            chunk_size,
            next_chunk_idx: 0,
            pending: Vec::with_capacity(chunk_size * 2),
            chunks_since_persist: 0,
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    async fn push_bytes(&mut self, bytes: &[u8]) -> IoResult<()> {
        self.pending.extend_from_slice(bytes);
        while self.pending.len() >= self.chunk_size {
            let chunk_data: Vec<u8> = self.pending.drain(..self.chunk_size).collect();
            self.chunks_since_persist += 1;
            let persist = self.chunks_since_persist >= META_PERSIST_INTERVAL_CHUNKS;
            if persist {
                self.chunks_since_persist = 0;
            }
            write_chunk_blocking(&self.shared, self.next_chunk_idx, chunk_data, persist).await?;
            self.next_chunk_idx += 1;
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn flush_remaining(&mut self) -> IoResult<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let trailing = take(&mut self.pending);
        write_chunk_blocking(&self.shared, self.next_chunk_idx, trailing, false).await?;
        self.next_chunk_idx += 1;
        Ok(())
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn should_stop_hls_download(
    shared: &SessionShared,
    grace_deadline: &mut Option<TokioInstant>,
) -> bool {
    if shared.cancel.load(Ordering::Relaxed) {
        return true;
    }
    let is_dropped = shared.state.lock().unwrap().active_readers == 0;
    is_grace_expired(is_dropped, grace_deadline)
}

#[tracing::instrument(level = "debug", skip_all)]
async fn fetch_vod_segments(client: &Client, url: &str) -> Option<Vec<String>> {
    let response = match client
        .get(url)
        .header(USER_AGENT, DEFAULT_USER_AGENT)
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => resp,
        Ok(resp) => {
            warn!(
                status = %resp.status(),
                "HLS playlist fetch returned non-success status, falling back"
            );
            return None;
        }
        Err(err) => {
            warn!("HLS playlist fetch failed, falling back: {}", err);
            return None;
        }
    };

    let body = match response.text().await {
        Ok(text) => text,
        Err(err) => {
            warn!("Failed to read HLS playlist text, falling back: {}", err);
            return None;
        }
    };

    parse_vod_segments(url, &body)
}

#[tracing::instrument(level = "debug", skip_all)]
async fn download_hls_segments(
    client: &Client,
    segments: &[String],
    shared: &Arc<SessionShared>,
    writer: &mut HlsChunkWriter,
) -> IoResult<bool> {
    let mut grace_deadline: Option<TokioInstant> = None;

    for segment_url in segments {
        if should_stop_hls_download(shared, &mut grace_deadline) {
            return Ok(false);
        }

        let response = client
            .get(segment_url)
            .header(USER_AGENT, DEFAULT_USER_AGENT)
            .send()
            .await
            .map_err(IoError::other)?;
        if !response.status().is_success() {
            return Err(IoError::other(format!(
                "HLS segment HTTP error: {}",
                response.status()
            )));
        }

        let mut stream = response.bytes_stream();
        while let Some(item) = stream.next().await {
            if should_stop_hls_download(shared, &mut grace_deadline) {
                return Ok(false);
            }
            let bytes = item.map_err(IoError::other)?;
            writer.push_bytes(&bytes).await?;
        }
    }

    writer.flush_remaining().await?;
    Ok(true)
}

/// [`CacheDownloader`] for plain VOD HLS (`.m3u8`) audio playlists.
pub(crate) struct HlsCacheDownloader;

#[async_trait]
impl CacheDownloader for HlsCacheDownloader {
    #[tracing::instrument(level = "debug", skip_all)]
    fn can_download(&self, url: &str) -> bool { is_hls_url(url) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn download(
        &self,
        url: &str,
        cache_key: &str,
        _start_ms: u64,
        shared: &Arc<SessionShared>,
        on_status_changed: Option<SubscriberList<(String, AudioCacheStatus)>>,
    ) -> bool {
        try_run_hls_downloader(url, cache_key, shared, on_status_changed).await
    }
}

/// Attempts to download and cache all segments of a VOD HLS media playlist into
/// `SparseCacheFile`.
///
/// Returns `true` if `url` was handled as a VOD HLS audio stream, or `false` if
/// the caller should fall back to standard HTTP caching.
#[tracing::instrument(level = "debug", skip_all)]
async fn try_run_hls_downloader(
    url: &str,
    cache_key: &str,
    shared: &Arc<SessionShared>,
    on_status_changed: Option<SubscriberList<(String, AudioCacheStatus)>>,
) -> bool {
    let client = Client::new();
    let Some(segments) = fetch_vod_segments(&client, url).await else {
        return false;
    };

    let download_started = Instant::now();
    let chunk_size = {
        let mut cache_state = shared.state.lock().unwrap();
        cache_state.store.meta.range_supported = false;
        cache_state.store.meta.chunk_size as usize
    };

    info!(
        segment_count = segments.len(),
        "Starting VOD HLS audio cache download"
    );

    let mut writer = HlsChunkWriter::new(Arc::clone(shared), chunk_size);
    match download_hls_segments(&client, &segments, shared, &mut writer).await {
        Ok(true) => {
            let mut cache_state = shared.state.lock().unwrap();
            if let Ok(len) = cache_state.store.file_len() {
                cache_state.store.meta.total_size = Some(len);
            }
            drop(cache_state);
            finalize_completed_stream(shared, download_started);
        }
        Ok(false) => {
            debug!("VOD HLS audio cache download stopped before completion");
        }
        Err(err) => {
            record_fatal_error(shared, url, &err);
        }
    }

    let is_complete = {
        let cache_state = shared.state.lock().unwrap();
        if let Err(err) = cache_state.store.persist_meta() {
            error!("Failed to persist HLS cache meta: {:?}", err);
        }
        cache_state.store.meta.complete
    };
    shared.condvar.notify_all();
    if let Some(notifier) = on_status_changed {
        let status = if is_complete {
            AudioCacheStatus::Cached
        } else {
            AudioCacheStatus::None
        };
        notifier.emit((cache_key.to_string(), status));
    }

    true
}
