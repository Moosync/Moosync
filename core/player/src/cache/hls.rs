use std::{
    collections::HashMap,
    io::{Error as IoError, Result as IoResult},
    mem::take,
    sync::{Arc, atomic::Ordering},
    time::Instant,
};

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::StreamExt;
use m3u8_rs::{ByteRange, KeyMethod, MediaSegment, Playlist, parse_playlist_res};
use reqwest::{
    Client, StatusCode,
    header::{RANGE, USER_AGENT},
};
use tokio::time::Instant as TokioInstant;
use tracing::{debug, error, info, warn};
use types::{player::AudioCacheStatus, subscription::SubscriberList};
use url::Url;

use super::downloader::{
    CacheDownloader, CacheState, DEFAULT_USER_AGENT, META_PERSIST_INTERVAL_CHUNKS, SessionShared,
    is_grace_expired, record_fatal_error, write_chunk_blocking,
};

const CRITICAL_UNKNOWN_TAGS: &[&str] = &["X-KEY", "X-MAP", "X-STREAM-INF", "X-BYTERANGE"];
const HLS_DATA_URI_PREFIXES: &[&str] = &[
    "data:application/vnd.apple.mpegurl;base64,",
    "data:application/x-mpegurl;base64,",
    "data:audio/mpegurl;base64,",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HlsByteRange {
    pub(crate) start: u64,
    pub(crate) end: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HlsSegment {
    pub(crate) url: String,
    pub(crate) byte_range: Option<HlsByteRange>,
}

/// Decodes an inline base64 HLS `.m3u8` data URI.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn decode_base64_hls_manifest(url: &str) -> Option<String> {
    let trimmed = url.trim();
    for prefix in HLS_DATA_URI_PREFIXES {
        if trimmed.len() > prefix.len() {
            let (head, encoded) = trimmed.split_at(prefix.len());
            if head.eq_ignore_ascii_case(prefix) {
                let cleaned: String = encoded
                    .chars()
                    .filter(|c| !c.is_ascii_whitespace())
                    .collect();
                let bytes = STANDARD.decode(cleaned).ok()?;
                return String::from_utf8(bytes).ok();
            }
        }
    }
    None
}

/// Returns `true` when `url` points to an HLS `.m3u8` playlist path or an
/// inline base64 HLS data URI.
///
/// # Example
/// ```ignore
/// assert!(is_hls_url("https://example.com/playlist/index.m3u8?sig=1"));
/// assert!(!is_hls_url("https://example.com/audio.mp3"));
/// ```
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn is_hls_url(url: &str) -> bool {
    if decode_base64_hls_manifest(url).is_some() {
        return true;
    }
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    parsed.path().to_ascii_lowercase().ends_with(".m3u8")
}

#[tracing::instrument(level = "trace", skip_all)]
fn is_supported_key_method(method: &KeyMethod, allow_cenc_ctr: bool) -> bool {
    match method {
        KeyMethod::None => true,
        KeyMethod::Other(name) if allow_cenc_ctr => {
            name.eq_ignore_ascii_case("SAMPLE-AES-CTR") || name.eq_ignore_ascii_case("ISO-23001-7")
        }
        _ => false,
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn is_cenc_ctr_method(method: &KeyMethod) -> bool {
    match method {
        KeyMethod::Other(name) => {
            name.eq_ignore_ascii_case("SAMPLE-AES-CTR") || name.eq_ignore_ascii_case("ISO-23001-7")
        }
        _ => false,
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn has_unparsed_critical_tag(segment: &MediaSegment) -> bool {
    segment.unknown_tags.iter().any(|ext_tag| {
        CRITICAL_UNKNOWN_TAGS
            .iter()
            .any(|critical| ext_tag.tag.eq_ignore_ascii_case(critical))
    })
}

#[tracing::instrument(level = "trace", skip_all)]
fn resolve_byte_range(raw: &ByteRange, implicit_offset: Option<u64>) -> Option<HlsByteRange> {
    if raw.length == 0 {
        return None;
    }
    let start = raw.offset.or(implicit_offset)?;
    let end = start.checked_add(raw.length - 1)?;
    Some(HlsByteRange { start, end })
}

#[tracing::instrument(level = "debug", skip_all)]
fn collapse_contiguous_byterange_segments(segments: Vec<HlsSegment>) -> Vec<HlsSegment> {
    if segments.len() <= 1 {
        return segments;
    }
    let first = &segments[0];
    let Some(first_range) = first.byte_range.as_ref() else {
        return segments;
    };
    if first_range.start != 0 {
        return segments;
    }

    let mut prev_end = first_range.end;
    for segment in &segments[1..] {
        if segment.url != first.url {
            return segments;
        }
        let Some(range) = segment.byte_range.as_ref() else {
            return segments;
        };
        let Some(expected_start) = prev_end.checked_add(1) else {
            return segments;
        };
        if range.start != expected_start {
            return segments;
        }
        prev_end = range.end;
    }

    vec![HlsSegment {
        url: first.url.clone(),
        byte_range: Some(HlsByteRange {
            start: 0,
            end: prev_end,
        }),
    }]
}

#[tracing::instrument(level = "debug", skip_all)]
fn parse_media_playlist(body: &str) -> Option<m3u8_rs::MediaPlaylist> {
    let parsed = parse_playlist_res(body.as_bytes()).ok()?;
    let Playlist::MediaPlaylist(playlist) = parsed else {
        return None;
    };
    if !playlist.end_list || playlist.segments.is_empty() {
        return None;
    }
    Some(playlist)
}

#[tracing::instrument(level = "trace", skip_all)]
fn resolve_segment_uri(base_url: Option<&Url>, uri: &str) -> Option<String> {
    if let Some(base) = base_url {
        return base.join(uri).ok().map(Into::into);
    }
    let parsed = Url::parse(uri).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    Some(parsed.into())
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn parse_vod_playlist(
    playlist_url: &str,
    body: &str,
    allow_cenc_ctr: bool,
) -> Option<Vec<HlsSegment>> {
    let is_data_uri = playlist_url
        .trim_start()
        .to_ascii_lowercase()
        .starts_with("data:");
    let base_url = if is_data_uri {
        None
    } else {
        Some(Url::parse(playlist_url).ok()?)
    };
    let playlist = parse_media_playlist(body)?;

    let mut init_segment: Option<HlsSegment> = None;
    let mut has_cenc_key = false;
    let mut media_segments = Vec::with_capacity(playlist.segments.len());
    let mut last_end_by_url: HashMap<String, u64> = HashMap::new();

    for segment in &playlist.segments {
        if has_unparsed_critical_tag(segment) {
            return None;
        }
        if let Some(ref key) = segment.key {
            if !is_supported_key_method(&key.method, allow_cenc_ctr) {
                return None;
            }
            if is_cenc_ctr_method(&key.method) {
                has_cenc_key = true;
            }
        }
        if let Some(ref map) = segment.map {
            if init_segment.is_some() {
                return None;
            }
            let init_url = resolve_segment_uri(base_url.as_ref(), &map.uri)?;
            let byte_range = match map.byte_range {
                Some(ref raw) => {
                    let resolved = resolve_byte_range(raw, Some(0))?;
                    last_end_by_url.insert(init_url.clone(), resolved.end);
                    Some(resolved)
                }
                None => None,
            };
            init_segment = Some(HlsSegment {
                url: init_url,
                byte_range,
            });
        }

        let seg_url = resolve_segment_uri(base_url.as_ref(), &segment.uri)?;
        let byte_range = match segment.byte_range {
            Some(ref raw) => {
                let implicit_offset = last_end_by_url
                    .get(&seg_url)
                    .and_then(|end| end.checked_add(1));
                let resolved = resolve_byte_range(raw, implicit_offset)?;
                last_end_by_url.insert(seg_url.clone(), resolved.end);
                Some(resolved)
            }
            None => None,
        };
        media_segments.push(HlsSegment {
            url: seg_url,
            byte_range,
        });
    }

    if has_cenc_key && init_segment.is_none() {
        return None;
    }

    let mut all_segments =
        Vec::with_capacity(media_segments.len() + usize::from(init_segment.is_some()));
    if let Some(init) = init_segment {
        all_segments.push(init);
    }
    all_segments.extend(media_segments);

    Some(collapse_contiguous_byterange_segments(all_segments))
}

struct HlsChunkWriter {
    shared: Arc<SessionShared>,
    chunk_size: usize,
    next_chunk_idx: usize,
    pending: Vec<u8>,
    chunks_since_persist: usize,
}

#[tracing::instrument(level = "debug", skip_all)]
fn finalize_hls_cache_state(
    cache_state: &mut CacheState,
    trailing: Option<(usize, Arc<Vec<u8>>)>,
    download_started: Instant,
) -> IoResult<()> {
    if let Some((chunk_idx, data)) = trailing {
        cache_state.store.write_chunk_arc(chunk_idx, data)?;
    }
    if let Ok(len) = cache_state.store.file_len() {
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
        error!("Failed to persist HLS cache meta: {:?}", err);
    }
    cache_state.stream_eof = true;
    Ok(())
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
    async fn flush_and_finalize(&mut self, download_started: Instant) -> IoResult<()> {
        let trailing = if self.pending.is_empty() {
            None
        } else {
            let chunk_idx = self.next_chunk_idx;
            self.next_chunk_idx += 1;
            Some((chunk_idx, Arc::new(take(&mut self.pending))))
        };

        let is_in_memory = self.shared.state.lock().unwrap().store.is_in_memory();
        if is_in_memory {
            let mut cache_state = self.shared.state.lock().unwrap();
            finalize_hls_cache_state(&mut cache_state, trailing, download_started)?;
            self.shared.condvar.notify_all();
        } else {
            let shared_clone = Arc::clone(&self.shared);
            tokio::task::spawn_blocking(move || {
                let mut cache_state = shared_clone.state.lock().unwrap();
                finalize_hls_cache_state(&mut cache_state, trailing, download_started)?;
                shared_clone.condvar.notify_all();
                Ok::<(), IoError>(())
            })
            .await
            .map_err(IoError::other)??;
        }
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
async fn fetch_vod_segments(
    client: &Client,
    url: &str,
    allow_cenc_ctr: bool,
) -> Option<Vec<HlsSegment>> {
    if let Some(inline_body) = decode_base64_hls_manifest(url) {
        return parse_vod_playlist(url, &inline_body, allow_cenc_ctr);
    }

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

    parse_vod_playlist(url, &body, allow_cenc_ctr)
}

#[tracing::instrument(level = "trace", skip_all)]
fn validate_segment_response(
    status: StatusCode,
    content_length: Option<u64>,
    byte_range: Option<&HlsByteRange>,
) -> IoResult<()> {
    let Some(range) = byte_range else {
        if status.is_success() {
            return Ok(());
        }
        return Err(IoError::other(format!("HLS segment HTTP error: {status}")));
    };

    if status == StatusCode::PARTIAL_CONTENT {
        return Ok(());
    }
    let expected_len = range
        .end
        .checked_sub(range.start)
        .and_then(|d| d.checked_add(1));
    if status == StatusCode::OK && range.start == 0 && content_length == expected_len {
        return Ok(());
    }
    Err(IoError::other(format!(
        "HLS byte-range segment HTTP error: status={status}, range={}-{}",
        range.start, range.end
    )))
}

#[tracing::instrument(level = "debug", skip_all)]
async fn download_hls_segments(
    client: &Client,
    segments: &[HlsSegment],
    shared: &Arc<SessionShared>,
    writer: &mut HlsChunkWriter,
) -> IoResult<bool> {
    let mut grace_deadline: Option<TokioInstant> = None;

    for segment in segments {
        if should_stop_hls_download(shared, &mut grace_deadline) {
            return Ok(false);
        }

        let mut request = client
            .get(&segment.url)
            .header(USER_AGENT, DEFAULT_USER_AGENT);
        if let Some(ref range) = segment.byte_range {
            request = request.header(RANGE, format!("bytes={}-{}", range.start, range.end));
        }
        let response = request.send().await.map_err(IoError::other)?;
        validate_segment_response(
            response.status(),
            response.content_length(),
            segment.byte_range.as_ref(),
        )?;

        let mut stream = response.bytes_stream();
        while let Some(item) = stream.next().await {
            if should_stop_hls_download(shared, &mut grace_deadline) {
                return Ok(false);
            }
            let bytes = item.map_err(IoError::other)?;
            writer.push_bytes(&bytes).await?;
        }
    }

    Ok(true)
}

/// [`CacheDownloader`] for plain VOD HLS (`.m3u8`) audio playlists.
pub(crate) struct HlsCacheDownloader;

#[async_trait]
impl CacheDownloader for HlsCacheDownloader {
    #[tracing::instrument(level = "debug", skip_all)]
    fn can_download(&self, url: &str) -> bool { is_hls_url(url) }

    #[tracing::instrument(level = "trace", skip_all)]
    fn seekable_while_downloading(&self) -> bool { false }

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
    let allow_cenc_ctr = shared
        .state
        .lock()
        .unwrap()
        .store
        .meta
        .decryption_key_hash
        .is_some();
    let Some(segments) = fetch_vod_segments(&client, url, allow_cenc_ctr).await else {
        if url.trim_start().to_ascii_lowercase().starts_with("data:") {
            record_fatal_error(
                shared,
                url,
                &IoError::other("Invalid or unsupported inline base64 HLS manifest"),
            );
            return true;
        }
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
            if let Err(err) = writer.flush_and_finalize(download_started).await {
                record_fatal_error(shared, url, &err);
            }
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
