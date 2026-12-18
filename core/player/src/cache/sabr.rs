use std::{
    future::Future,
    io::{Error as IoError, Result as IoResult},
    mem::take,
    pin::Pin,
    sync::{Arc, atomic::Ordering},
    time::Instant,
};

use async_trait::async_trait;
use tokio::time::Instant as TokioInstant;
use tracing::{Instrument, info};
use types::{player::AudioCacheStatus, subscription::SubscriberList};

use super::downloader::{
    CacheDownloader, META_PERSIST_INTERVAL_CHUNKS, SessionShared, finalize_completed_stream,
    is_grace_expired, record_fatal_error, write_chunk_blocking,
};
use crate::rodio::sabr::{
    SabrError,
    config::{SabrConfig, is_sabr_url},
    fetcher::{SabrCancelToken, SabrSegmentSink, stream_sabr_audio_at},
};

/// [`CacheDownloader`] for `sabr://` YouTube audio streams.
pub(crate) struct SabrCacheDownloader;

#[async_trait]
impl CacheDownloader for SabrCacheDownloader {
    #[tracing::instrument(level = "debug", skip_all)]
    fn can_download(&self, url: &str) -> bool { is_sabr_url(url) }

    #[tracing::instrument(level = "debug", skip_all)]
    fn validate(&self, url: &str) -> IoResult<()> {
        SabrConfig::parse(url).map(|_| ()).map_err(IoError::from)
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn seekable_while_downloading(&self) -> bool { false }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn download(
        &self,
        url: &str,
        cache_key: &str,
        start_ms: u64,
        shared: &Arc<SessionShared>,
        on_status_changed: Option<SubscriberList<(String, AudioCacheStatus)>>,
    ) -> bool {
        run_sabr_downloader(url, cache_key, start_ms, shared, on_status_changed).await;
        true
    }
}

struct DiskSabrSink {
    shared: Arc<SessionShared>,
    cancel: Arc<SabrCancelToken>,
    chunk_size: usize,
    next_chunk_idx: usize,
    pending: Vec<u8>,
    chunks_since_persist: usize,
    grace_deadline: Option<TokioInstant>,
}

impl DiskSabrSink {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(shared: Arc<SessionShared>, cancel: Arc<SabrCancelToken>, chunk_size: usize) -> Self {
        Self {
            shared,
            cancel,
            chunk_size,
            next_chunk_idx: 0,
            pending: Vec::with_capacity(chunk_size),
            chunks_since_persist: 0,
            grace_deadline: None,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn flush_remaining(&mut self) -> Result<(), SabrError> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let trailing = take(&mut self.pending);
        write_chunk_blocking(&self.shared, self.next_chunk_idx, trailing, false)
            .await
            .map_err(|err| SabrError::Protocol(err.to_string()))?;
        self.next_chunk_idx += 1;
        Ok(())
    }
}

impl SabrSegmentSink for DiskSabrSink {
    #[tracing::instrument(level = "trace", skip_all)]
    fn on_segment<'a>(
        &'a mut self,
        bytes: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = Result<(), SabrError>> + Send + 'a>> {
        Box::pin(
            async move {
                self.pending.extend_from_slice(&bytes);
                while self.pending.len() >= self.chunk_size {
                    let chunk_data: Vec<u8> = self.pending.drain(..self.chunk_size).collect();
                    self.chunks_since_persist += 1;
                    let persist = self.chunks_since_persist >= META_PERSIST_INTERVAL_CHUNKS;
                    if persist {
                        self.chunks_since_persist = 0;
                    }
                    write_chunk_blocking(&self.shared, self.next_chunk_idx, chunk_data, persist)
                        .await
                        .map_err(|err| SabrError::Protocol(err.to_string()))?;
                    self.next_chunk_idx += 1;
                }
                Ok(())
            }
            .in_current_span(),
        )
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn wait_if_paused<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(
            async move {
                if self.shared.cancel.load(Ordering::Relaxed) {
                    self.cancel.cancel();
                    return false;
                }
                let is_dropped = self.shared.state.lock().unwrap().active_readers == 0;
                if is_grace_expired(is_dropped, &mut self.grace_deadline) {
                    self.cancel.cancel();
                    return false;
                }
                true
            }
            .in_current_span(),
        )
    }
}

/// Streams a `sabr://` URL into `SparseCacheFile` chunks and updates cache
/// completion metadata on EOF.
#[tracing::instrument(level = "debug", skip_all)]
async fn run_sabr_downloader(
    url: &str,
    cache_key: &str,
    start_ms: u64,
    shared: &Arc<SessionShared>,
    on_status_changed: Option<SubscriberList<(String, AudioCacheStatus)>>,
) {
    let download_started = Instant::now();
    let config = match SabrConfig::parse(url) {
        Ok(cfg) => cfg,
        Err(err) => {
            record_fatal_error(shared, url, &IoError::from(err));
            if let Some(notifier) = on_status_changed {
                notifier.emit((cache_key.to_string(), AudioCacheStatus::None));
            }
            return;
        }
    };

    let chunk_size = {
        let mut cache_state = shared.state.lock().unwrap();
        cache_state.store.meta.range_supported = false;
        if cache_state.store.meta.content_type.is_none() {
            cache_state.store.meta.content_type = config.mime_type.clone();
        }
        cache_state.store.meta.chunk_size as usize
    };

    let cancel = Arc::new(SabrCancelToken::new());
    info!(
        itag = config.format_id.itag,
        mime = ?config.mime_type,
        "Starting SABR audio cache download"
    );
    let mut sink = DiskSabrSink::new(Arc::clone(shared), Arc::clone(&cancel), chunk_size);
    match stream_sabr_audio_at(&config, start_ms as i64, &mut sink, cancel).await {
        Ok(()) => {
            if let Err(err) = sink.flush_remaining().await {
                record_fatal_error(shared, url, &IoError::from(err));
            } else {
                let mut cache_state = shared.state.lock().unwrap();
                if let Ok(len) = cache_state.store.file_len() {
                    cache_state.store.meta.total_size = Some(len);
                }
                drop(cache_state);
                finalize_completed_stream(shared, download_started);
            }
        }
        Err(err) => {
            record_fatal_error(shared, url, &IoError::from(err));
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
        notifier.emit((cache_key.to_string(), status));
    }
}
