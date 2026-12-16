use std::{
    future::Future,
    io::{Error as IoError, ErrorKind, Read, Result as IoResult, Seek, SeekFrom},
    pin::Pin,
    sync::{Arc, Condvar, Mutex},
    thread,
};

use tokio::{
    runtime::{Builder, Handle},
    sync::Notify,
};
use tracing::{Instrument, error};
use types::player::CachedStream;

use super::{
    SabrError,
    config::SabrConfig,
    fetcher::{SabrCancelToken, SabrSegmentSink, stream_sabr_audio_at},
};

const SABR_READAHEAD_BYTES: usize = 2 * 1024 * 1024;

struct ReaderBufferState {
    data: Vec<u8>,
    requested_offset: u64,
    eof: bool,
    fatal_error: Option<String>,
}

struct ReaderShared {
    state: Mutex<ReaderBufferState>,
    condvar: Condvar,
    wake_bg: Notify,
    cancel: Arc<SabrCancelToken>,
}

struct InMemorySabrSink {
    shared: Arc<ReaderShared>,
}

impl SabrSegmentSink for InMemorySabrSink {
    #[tracing::instrument(level = "trace", skip_all)]
    fn on_segment<'a>(
        &'a mut self,
        bytes: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = Result<(), SabrError>> + Send + 'a>> {
        Box::pin(
            async move {
                let mut state = self.shared.state.lock().unwrap();
                state.data.extend_from_slice(&bytes);
                self.shared.condvar.notify_all();
                Ok(())
            }
            .in_current_span(),
        )
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn wait_if_paused<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(
            async move {
                loop {
                    if self.shared.cancel.is_cancelled() {
                        return false;
                    }
                    let should_wait = {
                        let state = self.shared.state.lock().unwrap();
                        let target_limit = state
                            .requested_offset
                            .saturating_add(SABR_READAHEAD_BYTES as u64);
                        (state.data.len() as u64) >= target_limit
                    };
                    if !should_wait {
                        return true;
                    }
                    self.shared.wake_bg.notified().await;
                }
            }
            .in_current_span(),
        )
    }
}

/// In-memory [`CachedStream`] backed by a background SABR fetcher.
///
/// Used when disk audio caching is disabled; when disk caching is enabled,
/// `DiskAudioCacheContext` writes SABR streams directly to `SparseCacheFile`.
///
/// # Example
/// ```ignore
/// let config = SabrConfig::parse("sabr://stream?...")?;
/// let mut reader = SabrStreamReader::open(config);
/// let mut header = [0u8; 16];
/// reader.read_exact(&mut header)?;
/// ```
pub struct SabrStreamReader {
    shared: Arc<ReaderShared>,
    cursor: u64,
}

impl SabrStreamReader {
    /// Spawns a background SABR download task and returns a `Read + Seek`
    /// stream positioned at byte `0`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn open(config: SabrConfig) -> Self { Self::open_at(config, 0) }

    /// Spawns a background SABR download task starting at `start_ms`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn open_at(config: SabrConfig, start_ms: i64) -> Self {
        Self::open_at_with_handle(config, start_ms, Handle::try_current().ok())
    }

    /// Spawns a background SABR download task starting at `start_ms` using
    /// `runtime_handle` when called from a non-Tokio thread (such as an audio
    /// callback thread).
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn open_at_with_handle(
        config: SabrConfig,
        start_ms: i64,
        runtime_handle: Option<Handle>,
    ) -> Self {
        let cancel = Arc::new(SabrCancelToken::new());
        let shared = Arc::new(ReaderShared {
            state: Mutex::new(ReaderBufferState {
                data: Vec::new(),
                requested_offset: 0,
                eof: false,
                fatal_error: None,
            }),
            condvar: Condvar::new(),
            wake_bg: Notify::new(),
            cancel: Arc::clone(&cancel),
        });

        let shared_for_task = Arc::clone(&shared);
        let download_future = async move {
            let mut sink = InMemorySabrSink {
                shared: Arc::clone(&shared_for_task),
            };
            let result = stream_sabr_audio_at(&config, start_ms, &mut sink, cancel).await;
            let mut state = shared_for_task.state.lock().unwrap();
            match result {
                Ok(()) => {
                    state.eof = true;
                }
                Err(err) => {
                    error!("SABR in-memory stream failed: {}", err);
                    state.fatal_error = Some(err.to_string());
                }
            }
            shared_for_task.condvar.notify_all();
        }
        .in_current_span();

        if let Some(handle) = runtime_handle {
            handle.spawn(download_future);
        } else {
            thread::spawn(
                move || match Builder::new_current_thread().enable_all().build() {
                    Ok(runtime) => runtime.block_on(download_future),
                    Err(err) => {
                        error!("Failed to build fallback SABR runtime: {}", err);
                    }
                },
            );
        }

        Self { shared, cursor: 0 }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn ensure_available(&self, target_end: u64) -> IoResult<()> {
        let mut state = self.shared.state.lock().unwrap();
        if target_end > state.requested_offset {
            state.requested_offset = target_end;
            self.shared.wake_bg.notify_one();
        }
        while (state.data.len() as u64) < target_end && !state.eof {
            if let Some(ref err) = state.fatal_error {
                return Err(IoError::other(err.clone()));
            }
            if self.shared.cancel.is_cancelled() {
                return Err(IoError::new(
                    ErrorKind::Interrupted,
                    "SABR stream cancelled",
                ));
            }
            state = self.shared.condvar.wait(state).unwrap();
        }
        if let Some(ref err) = state.fatal_error {
            return Err(IoError::other(err.clone()));
        }
        Ok(())
    }
}

impl Read for SabrStreamReader {
    #[tracing::instrument(level = "trace", skip_all)]
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        if buf.is_empty() {
            return Ok(0);
        }

        let mut state = self.shared.state.lock().unwrap();
        if self.cursor > state.requested_offset {
            state.requested_offset = self.cursor;
        }
        let readahead_remaining = (state.data.len() as u64).saturating_sub(self.cursor);
        if readahead_remaining < (SABR_READAHEAD_BYTES / 2) as u64 {
            self.shared.wake_bg.notify_one();
        }

        while self.cursor >= state.data.len() as u64 {
            if state.eof {
                return Ok(0);
            }
            if let Some(ref err) = state.fatal_error {
                return Err(IoError::other(err.clone()));
            }
            if self.shared.cancel.is_cancelled() {
                return Err(IoError::new(
                    ErrorKind::Interrupted,
                    "SABR stream cancelled",
                ));
            }
            state = self.shared.condvar.wait(state).unwrap();
        }

        let start = self.cursor as usize;
        let available = state.data.len() - start;
        let count = buf.len().min(available);
        buf[..count].copy_from_slice(&state.data[start..start + count]);
        self.cursor += count as u64;
        state.requested_offset = state.requested_offset.max(self.cursor);
        Ok(count)
    }
}

impl Seek for SabrStreamReader {
    #[tracing::instrument(level = "debug", skip_all)]
    fn seek(&mut self, pos: SeekFrom) -> IoResult<u64> {
        let target = match pos {
            SeekFrom::Start(offset) => offset,
            SeekFrom::Current(delta) => self.cursor.checked_add_signed(delta).ok_or_else(|| {
                IoError::new(
                    ErrorKind::InvalidInput,
                    "Cannot seek before start of stream",
                )
            })?,
            SeekFrom::End(delta) => {
                let state = self.shared.state.lock().unwrap();
                if !state.eof {
                    return Err(IoError::new(
                        ErrorKind::Unsupported,
                        "SABR stream total size unknown before EOF",
                    ));
                }
                (state.data.len() as u64)
                    .checked_add_signed(delta)
                    .ok_or_else(|| {
                        IoError::new(
                            ErrorKind::InvalidInput,
                            "Cannot seek before start of stream",
                        )
                    })?
            }
        };

        self.ensure_available(target)?;
        let state = self.shared.state.lock().unwrap();
        self.cursor = target.min(state.data.len() as u64);
        Ok(self.cursor)
    }
}

impl CachedStream for SabrStreamReader {
    #[tracing::instrument(level = "trace", skip_all)]
    fn total_size(&self) -> Option<u64> {
        let state = self.shared.state.lock().unwrap();
        state.eof.then_some(state.data.len() as u64)
    }
}

impl Drop for SabrStreamReader {
    fn drop(&mut self) {
        self.shared.cancel.cancel();
        self.shared.wake_bg.notify_waiters();
        self.shared.condvar.notify_all();
    }
}
