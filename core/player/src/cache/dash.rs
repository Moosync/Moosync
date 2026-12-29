use std::{
    io::{Error as IoError, Result as IoResult},
    mem::take,
    sync::{Arc, LazyLock, atomic::Ordering},
    time::Instant,
};

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::StreamExt;
use playdash::{ContentKind, DashManifest, segment::SegmentLocation};
use regex::Regex;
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

const DASH_DATA_URI_PREFIX: &str = "data:application/dash+xml;base64,";
const SUPPORTED_PROTECTION_SCHEMES: &[&str] = &["cenc", "cbcs", "cens", "cbc1"];

static DEFAULT_KID_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(?:cenc:)?default_KID\s*=\s*["']([^"']+)["']"#)
        .expect("default_KID regex must be valid")
});
static BASE_URL_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<BaseURL[^>]*>\s*([^<]+?)\s*</BaseURL>"#)
        .expect("BaseURL regex must be valid")
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DashByteRange {
    pub(crate) start: u64,
    pub(crate) end: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DashSegment {
    pub(crate) url: String,
    pub(crate) byte_range: Option<DashByteRange>,
}

/// Decodes an inline `data:application/dash+xml;base64,...` MPD manifest URI.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn decode_base64_dash_manifest(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.len() <= DASH_DATA_URI_PREFIX.len() {
        return None;
    }
    let (prefix, encoded) = trimmed.split_at(DASH_DATA_URI_PREFIX.len());
    if !prefix.eq_ignore_ascii_case(DASH_DATA_URI_PREFIX) {
        return None;
    }
    let cleaned: String = encoded
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let bytes = STANDARD.decode(cleaned).ok()?;
    String::from_utf8(bytes).ok()
}

/// Returns `true` when `url` is a remote `.mpd` URL or an inline base64 DASH
/// data URI.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn is_dash_url(url: &str) -> bool {
    if decode_base64_dash_manifest(url).is_some() {
        return true;
    }
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    matches!(parsed.scheme(), "http" | "https")
        && parsed.path().to_ascii_lowercase().ends_with(".mpd")
}

/// Extracts and normalizes the first `cenc:default_KID` attribute as a 32-char
/// lowercase hex string (dashes stripped).
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn extract_default_kid(xml: &str) -> Option<String> {
    let caps = DEFAULT_KID_REGEX.captures(xml)?;
    let normalized: String = caps
        .get(1)?
        .as_str()
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if normalized.is_empty() {
        return None;
    }
    Some(normalized)
}

#[tracing::instrument(level = "trace", skip_all)]
fn is_protection_supported(scheme: Option<&str>, xml: &str, allow_encrypted: bool) -> bool {
    let has_content_protection = xml.to_ascii_lowercase().contains("<contentprotection");
    if scheme.is_none() && !has_content_protection {
        return true;
    }
    if !allow_encrypted {
        return false;
    }
    match scheme {
        Some(value) => {
            let lower = value.to_ascii_lowercase();
            SUPPORTED_PROTECTION_SCHEMES
                .iter()
                .any(|supported| *supported == lower)
        }
        None => true,
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn convert_segment_location(location: SegmentLocation) -> Option<DashSegment> {
    let url = location.url.trim().to_string();
    if url.is_empty() {
        return None;
    }
    let byte_range = location.range.map(|range| DashByteRange {
        start: *range.start(),
        end: *range.end(),
    });
    Some(DashSegment { url, byte_range })
}

#[tracing::instrument(level = "debug", skip_all)]
fn collapse_contiguous_byterange_segments(segments: Vec<DashSegment>) -> Vec<DashSegment> {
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

    vec![DashSegment {
        url: first.url.clone(),
        byte_range: Some(DashByteRange {
            start: 0,
            end: prev_end,
        }),
    }]
}

#[tracing::instrument(level = "debug", skip_all)]
fn fallback_single_base_url_segment(manifest_url: &str, xml: &str) -> Option<Vec<DashSegment>> {
    let caps = BASE_URL_REGEX.captures(xml)?;
    let raw_url = caps.get(1)?.as_str().trim();
    if raw_url.is_empty() {
        return None;
    }
    let resolved = if manifest_url.starts_with("http://") || manifest_url.starts_with("https://") {
        let base = Url::parse(manifest_url).ok()?;
        base.join(raw_url).ok()?.into()
    } else {
        let parsed = Url::parse(raw_url).ok()?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return None;
        }
        parsed.into()
    };
    Some(vec![DashSegment {
        url: resolved,
        byte_range: None,
    }])
}

/// Returns `true` when the DASH/HLS audio codec string is decodable on this
/// platform.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn is_supported_audio_codec(codecs: Option<&str>) -> bool {
    let Some(raw) = codecs else {
        return true;
    };
    let lower = raw.to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    const SUPPORTED: &[&str] = &[
        "mp4a", "aac", "flac", "opus", "vorbis", "mp3", "alac", "ec-3", "eac3",
    ];
    raw.split(',').all(|part| {
        let token = part.trim().to_ascii_lowercase();
        token.is_empty() || SUPPORTED.iter().any(|prefix| token.starts_with(prefix))
    })
}

/// Higher rank is preferred when choosing between decodable audio
/// representations.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn audio_codec_preference_rank(codecs: Option<&str>) -> u8 {
    let is_alac = codecs
        .map(|c| c.to_ascii_lowercase().contains("alac"))
        .unwrap_or(false);
    if cfg!(target_os = "android") && is_alac {
        1
    } else {
        2
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn select_audio_representation_id(manifest: &DashManifest) -> Option<String> {
    let mut best: Option<(u8, u64, String)> = None;
    let mut fallback: Option<(u64, String)> = None;

    for rep in manifest.representations_of(ContentKind::Audio) {
        let bw = rep.bandwidth.unwrap_or(0);
        if fallback.as_ref().is_none_or(|(best_bw, _)| bw > *best_bw) {
            fallback = Some((bw, rep.id.to_string()));
        }
        if is_supported_audio_codec(rep.codecs) {
            let rank = audio_codec_preference_rank(rep.codecs);
            if best
                .as_ref()
                .is_none_or(|(best_rank, best_bw, _)| (rank, bw) > (*best_rank, *best_bw))
            {
                best = Some((rank, bw, rep.id.to_string()));
            }
        }
    }

    best.map(|(_, _, id)| id)
        .or_else(|| fallback.map(|(_, id)| id))
}

/// Parses a VOD MPEG-DASH MPD manifest into ordered init + media segments for
/// the best audio representation.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn parse_vod_dash_manifest(
    manifest_url: &str,
    xml: &str,
    allow_encrypted: bool,
) -> Option<Vec<DashSegment>> {
    let mut manifest = match DashManifest::new(xml) {
        Ok(parsed) => parsed,
        Err(err) => {
            warn!("Failed to parse DASH MPD manifest: {:?}", err);
            return None;
        }
    };
    if manifest_url.starts_with("http://") || manifest_url.starts_with("https://") {
        manifest = match manifest.with_base_url(manifest_url) {
            Ok(with_base) => with_base,
            Err(err) => {
                warn!("Invalid DASH base URL {}: {:?}", manifest_url, err);
                return None;
            }
        };
    }

    if manifest.is_live() {
        warn!("Rejecting live DASH MPD manifest");
        return None;
    }

    let rep_id = select_audio_representation_id(&manifest)?;
    let scheme = match manifest.protection_scheme(&rep_id) {
        Ok(value) => value,
        Err(err) => {
            warn!("Failed to inspect DASH protection scheme: {:?}", err);
            return None;
        }
    };
    if !is_protection_supported(scheme.as_deref(), xml, allow_encrypted) {
        warn!(
            scheme = ?scheme,
            allow_encrypted,
            "DASH representation uses unsupported or missing encryption key"
        );
        return None;
    }

    let segments = match manifest.segments(&rep_id) {
        Ok(resolved) => resolved,
        Err(err) => {
            debug!(
                "DASH segment resolution failed for {}, checking single BaseURL fallback: {:?}",
                rep_id, err
            );
            return fallback_single_base_url_segment(manifest_url, xml);
        }
    };

    let mut ordered = Vec::with_capacity(segments.media_len() + 1);
    if let Some(init) = convert_segment_location(segments.init().clone()) {
        ordered.push(init);
    }
    for media in segments.media() {
        if let Some(seg) = convert_segment_location(media) {
            ordered.push(seg);
        }
    }
    if ordered.is_empty() {
        return None;
    }

    Some(collapse_contiguous_byterange_segments(ordered))
}

struct DashChunkWriter {
    shared: Arc<SessionShared>,
    chunk_size: usize,
    next_chunk_idx: usize,
    pending: Vec<u8>,
    chunks_since_persist: usize,
}

#[tracing::instrument(level = "debug", skip_all)]
fn finalize_dash_cache_state(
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
            "DASH audio cache download complete"
        );
    }
    if let Err(err) = cache_state.store.persist_meta() {
        error!("Failed to persist DASH cache meta: {:?}", err);
    }
    cache_state.stream_eof = true;
    Ok(())
}

impl DashChunkWriter {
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
            finalize_dash_cache_state(&mut cache_state, trailing, download_started)?;
            self.shared.condvar.notify_all();
        } else {
            let shared_clone = Arc::clone(&self.shared);
            tokio::task::spawn_blocking(move || {
                let mut cache_state = shared_clone.state.lock().unwrap();
                finalize_dash_cache_state(&mut cache_state, trailing, download_started)?;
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
fn should_stop_dash_download(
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
async fn fetch_dash_xml(client: &Client, url: &str) -> Result<String, IoError> {
    if let Some(inline_xml) = decode_base64_dash_manifest(url) {
        return Ok(inline_xml);
    }
    let response = client
        .get(url)
        .header(USER_AGENT, DEFAULT_USER_AGENT)
        .send()
        .await
        .map_err(IoError::other)?;
    if !response.status().is_success() {
        return Err(IoError::other(format!(
            "DASH MPD fetch returned HTTP {}",
            response.status()
        )));
    }
    response.text().await.map_err(IoError::other)
}

#[tracing::instrument(level = "trace", skip_all)]
fn validate_segment_response(
    status: StatusCode,
    content_length: Option<u64>,
    byte_range: Option<&DashByteRange>,
) -> IoResult<()> {
    let Some(range) = byte_range else {
        if status.is_success() {
            return Ok(());
        }
        return Err(IoError::other(format!("DASH segment HTTP error: {status}")));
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
        "DASH byte-range segment HTTP error: status={status}, range={}-{}",
        range.start, range.end
    )))
}

#[tracing::instrument(level = "debug", skip_all)]
async fn download_dash_segments(
    client: &Client,
    segments: &[DashSegment],
    shared: &Arc<SessionShared>,
    writer: &mut DashChunkWriter,
) -> IoResult<bool> {
    let mut grace_deadline: Option<TokioInstant> = None;

    for segment in segments {
        if should_stop_dash_download(shared, &mut grace_deadline) {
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
            if should_stop_dash_download(shared, &mut grace_deadline) {
                return Ok(false);
            }
            let bytes = item.map_err(IoError::other)?;
            writer.push_bytes(&bytes).await?;
        }
    }

    Ok(true)
}

/// [`CacheDownloader`] for VOD MPEG-DASH `.mpd` URLs and inline base64 MPD data
/// URIs (unencrypted and CENC/CBCS encrypted streams decrypted by FFmpeg).
pub(crate) struct DashCacheDownloader;

#[async_trait]
impl CacheDownloader for DashCacheDownloader {
    #[tracing::instrument(level = "debug", skip_all)]
    fn can_download(&self, url: &str) -> bool { is_dash_url(url) }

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
        run_dash_downloader(url, cache_key, shared, on_status_changed).await;
        true
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn run_dash_downloader(
    url: &str,
    cache_key: &str,
    shared: &Arc<SessionShared>,
    on_status_changed: Option<SubscriberList<(String, AudioCacheStatus)>>,
) {
    let client = Client::new();
    let xml = match fetch_dash_xml(&client, url).await {
        Ok(xml) => xml,
        Err(err) => {
            record_fatal_error(shared, url, &err);
            return;
        }
    };

    let allow_encrypted = {
        let cache_state = shared.state.lock().unwrap();
        cache_state.allow_encrypted || cache_state.store.meta.decryption_key_hash.is_some()
    };
    let Some(segments) = parse_vod_dash_manifest(url, &xml, allow_encrypted) else {
        record_fatal_error(
            shared,
            url,
            &IoError::other("Unsupported, live, or encrypted DASH manifest without key"),
        );
        return;
    };

    let download_started = Instant::now();
    let chunk_size = {
        let mut cache_state = shared.state.lock().unwrap();
        cache_state.store.meta.range_supported = false;
        cache_state.store.meta.chunk_size as usize
    };

    info!(
        segment_count = segments.len(),
        "Starting VOD DASH audio cache download"
    );

    let mut writer = DashChunkWriter::new(Arc::clone(shared), chunk_size);
    match download_dash_segments(&client, &segments, shared, &mut writer).await {
        Ok(true) => {
            if let Err(err) = writer.flush_and_finalize(download_started).await {
                record_fatal_error(shared, url, &err);
            }
        }
        Ok(false) => {
            debug!("VOD DASH audio cache download stopped before completion");
        }
        Err(err) => {
            record_fatal_error(shared, url, &err);
        }
    }

    let is_complete = {
        let cache_state = shared.state.lock().unwrap();
        if let Err(err) = cache_state.store.persist_meta() {
            error!("Failed to persist DASH cache meta: {:?}", err);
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
}
