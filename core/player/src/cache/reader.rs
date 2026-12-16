use std::{
    collections::VecDeque,
    io::{Error as IoError, ErrorKind, Read, Result as IoResult, Seek, SeekFrom},
    time::Duration,
};

use types::player::CachedStream;

use super::downloader::{CacheState, ChunkCacheSession};

const READAHEAD_CHUNKS: usize = 2;
const TOTAL_SIZE_WAIT_TIMEOUT: Duration = Duration::from_secs(5);

/// A single chunk cached in memory for sequential read-ahead.
#[derive(Debug, Clone)]
pub(crate) struct CachedChunk {
    pub(crate) index: usize,
    pub(crate) data: Vec<u8>,
}

/// Seekable stream reader backed by a [`ChunkCacheSession`] with a 2-chunk RAM
/// read-ahead window.
pub struct CachedHttpReader {
    session: ChunkCacheSession,
    cursor: u64,
    chunk_size: u64,
    pub(crate) prefetched: VecDeque<CachedChunk>,
}

impl CachedHttpReader {
    /// Creates a reader positioned at byte `0` for `session`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(session: ChunkCacheSession) -> Self {
        let chunk_size = u64::from(session.shared.state.lock().unwrap().store.meta.chunk_size);
        Self {
            session,
            cursor: 0,
            chunk_size,
            prefetched: VecDeque::with_capacity(READAHEAD_CHUNKS + 1),
        }
    }

    /// Copies bytes for `chunk_idx` starting at `in_chunk_offset` from the
    /// in-memory window.
    #[tracing::instrument(level = "trace", skip_all)]
    fn read_from_prefetched(
        &self,
        chunk_idx: usize,
        in_chunk_offset: usize,
        buf: &mut [u8],
    ) -> Option<usize> {
        let chunk = self.prefetched.iter().find(|c| c.index == chunk_idx)?;
        if in_chunk_offset >= chunk.data.len() {
            return None;
        }
        let n = buf.len().min(chunk.data.len() - in_chunk_offset);
        buf[..n].copy_from_slice(&chunk.data[in_chunk_offset..in_chunk_offset + n]);
        Some(n)
    }

    /// Reads a single complete chunk from `.part` into memory, returning `None`
    /// if past EOF.
    #[tracing::instrument(level = "trace", skip_all)]
    fn read_chunk_from_disk(
        cache_state: &mut CacheState,
        chunk_idx: usize,
        chunk_size: u64,
    ) -> IoResult<Option<CachedChunk>> {
        let offset = (chunk_idx as u64) * chunk_size;
        let chunk_end = match cache_state.store.meta.total_size {
            Some(total) => (offset + chunk_size).min(total),
            None => offset + chunk_size,
        };
        if chunk_end <= offset {
            return Ok(None);
        }

        let target_len = (chunk_end - offset) as usize;
        let mut data = vec![0u8; target_len];
        let mut filled = 0;
        while filled < target_len {
            let n = cache_state
                .store
                .read_at(offset + filled as u64, &mut data[filled..])?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        data.truncate(filled);
        if data.is_empty() {
            return Ok(None);
        }
        Ok(Some(CachedChunk {
            index: chunk_idx,
            data,
        }))
    }

    /// Populates `prefetched` with `chunk_idx` and up to `READAHEAD_CHUNKS`
    /// following available chunks.
    #[tracing::instrument(level = "trace", skip_all)]
    fn load_chunk_window(
        prefetched: &mut VecDeque<CachedChunk>,
        chunk_size: u64,
        cache_state: &mut CacheState,
        chunk_idx: usize,
    ) -> IoResult<()> {
        let max_idx = chunk_idx + READAHEAD_CHUNKS;
        prefetched.retain(|c| c.index >= chunk_idx && c.index <= max_idx);

        for idx in chunk_idx..=max_idx {
            let already_cached = prefetched.iter().any(|c| c.index == idx);
            if !already_cached
                && cache_state.store.meta.has_chunk(idx)
                && let Some(chunk) = Self::read_chunk_from_disk(cache_state, idx, chunk_size)?
            {
                prefetched.push_back(chunk);
            }
        }
        Ok(())
    }

    /// Waits until `chunk_idx` is available on disk and loaded into RAM,
    /// returning `false` on EOF.
    #[tracing::instrument(level = "trace", skip_all)]
    fn wait_for_chunk(&mut self, chunk_idx: usize) -> IoResult<bool> {
        let mut cache_state = self.session.shared.state.lock().unwrap();
        loop {
            if let Some(total) = cache_state.store.meta.total_size
                && self.cursor >= total
            {
                return Ok(false);
            }

            if cache_state.store.meta.has_chunk(chunk_idx) {
                Self::load_chunk_window(
                    &mut self.prefetched,
                    self.chunk_size,
                    &mut cache_state,
                    chunk_idx,
                )?;
                return Ok(true);
            }

            if let Some(ref err) = cache_state.fatal_error {
                return Err(IoError::other(err.clone()));
            }

            if cache_state.stream_eof && cache_state.store.meta.total_size.is_none() {
                return Ok(false);
            }

            cache_state.requested_chunk = Some(chunk_idx);
            self.session.shared.wake_bg.notify_one();
            cache_state = self.session.shared.condvar.wait(cache_state).unwrap();
        }
    }

    /// Resolves a `SeekFrom` target into an absolute byte offset without
    /// wrapping past 0.
    #[tracing::instrument(level = "trace", skip_all)]
    fn resolve_seek_offset(&self, pos: SeekFrom, cache_state: &CacheState) -> IoResult<u64> {
        match pos {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::Current(offset) => self.cursor.checked_add_signed(offset),
            SeekFrom::End(offset) => {
                let Some(total) = cache_state.store.meta.total_size else {
                    return Err(IoError::new(
                        ErrorKind::Unsupported,
                        "Total stream size unknown",
                    ));
                };
                total.checked_add_signed(offset)
            }
        }
        .ok_or_else(|| {
            IoError::new(
                ErrorKind::InvalidInput,
                "Cannot seek before start of stream",
            )
        })
    }
}

impl Read for CachedHttpReader {
    #[tracing::instrument(level = "trace", skip_all)]
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        if buf.is_empty() {
            return Ok(0);
        }

        let chunk_idx = (self.cursor / self.chunk_size) as usize;
        let in_chunk_offset = (self.cursor % self.chunk_size) as usize;
        while self.prefetched.front().is_some_and(|c| c.index < chunk_idx) {
            self.prefetched.pop_front();
        }

        if let Some(n) = self.read_from_prefetched(chunk_idx, in_chunk_offset, buf) {
            self.cursor += n as u64;
            return Ok(n);
        }

        if !self.wait_for_chunk(chunk_idx)? {
            return Ok(0);
        }

        let n = self
            .read_from_prefetched(chunk_idx, in_chunk_offset, buf)
            .unwrap_or(0);
        self.cursor += n as u64;
        Ok(n)
    }
}

impl Seek for CachedHttpReader {
    #[tracing::instrument(level = "debug", skip_all)]
    fn seek(&mut self, pos: SeekFrom) -> IoResult<u64> {
        let mut cache_state = self.session.shared.state.lock().unwrap();
        self.cursor = self.resolve_seek_offset(pos, &cache_state)?;

        let chunk_idx = (self.cursor / self.chunk_size) as usize;
        self.prefetched
            .retain(|c| c.index >= chunk_idx && c.index <= chunk_idx + READAHEAD_CHUNKS);
        if !cache_state.store.meta.has_chunk(chunk_idx) {
            cache_state.requested_chunk = Some(chunk_idx);
            self.session.shared.wake_bg.notify_one();
        }
        Ok(self.cursor)
    }
}

impl CachedStream for CachedHttpReader {
    /// Returns the total byte length once HTTP headers arrive, waiting up to
    /// `TOTAL_SIZE_WAIT_TIMEOUT`.
    #[tracing::instrument(level = "trace", skip_all)]
    fn total_size(&self) -> Option<u64> {
        let mut cache_state = self.session.shared.state.lock().unwrap();
        while cache_state.store.meta.total_size.is_none()
            && cache_state.fatal_error.is_none()
            && !cache_state.stream_eof
            && cache_state.store.meta.bitmap.is_empty()
        {
            let (next_state, timeout) = self
                .session
                .shared
                .condvar
                .wait_timeout(cache_state, TOTAL_SIZE_WAIT_TIMEOUT)
                .unwrap();
            cache_state = next_state;
            if timeout.timed_out() {
                break;
            }
        }
        cache_state.store.meta.total_size
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn is_seekable(&self) -> bool {
        let cache_state = self.session.shared.state.lock().unwrap();
        cache_state.seekable_while_downloading || cache_state.store.meta.total_size.is_some()
    }
}
