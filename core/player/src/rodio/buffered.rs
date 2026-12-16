use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{SyncSender, sync_channel},
    },
    thread::{Builder as ThreadBuilder, JoinHandle},
    time::Duration,
};

use rodio::{ChannelCount, Sample, SampleRate, Source, source::SeekError};
use tracing::error;

const CHUNK_SAMPLES: usize = 8192;
const DEFAULT_BUFFER_SECONDS: usize = 4;
const MIN_BUFFER_CHUNKS: usize = 4;

struct BufferState {
    chunks: VecDeque<Vec<Sample>>,
    eof: bool,
    closed: bool,
    pending_seek: Option<(Duration, SyncSender<Result<(), SeekError>>)>,
}

struct BufferShared {
    state: Mutex<BufferState>,
    not_empty: Condvar,
    not_full: Condvar,
    max_chunks: usize,
}

/// Wraps a [`Source`] with a background decode thread that pre-decodes PCM
/// samples into a bounded RAM queue so the audio callback never stalls on I/O.
///
/// # Example
/// ```ignore
/// let buffered = BufferedSource::new(decoder);
/// sink.append(buffered);
/// ```
pub(crate) struct BufferedSource {
    shared: Arc<BufferShared>,
    channels: ChannelCount,
    sample_rate: SampleRate,
    total_duration: Option<Duration>,
    current_chunk: Vec<Sample>,
    cursor: usize,
    _worker: Option<JoinHandle<()>>,
}

#[tracing::instrument(level = "debug", skip_all)]
fn compute_max_chunks(
    channels: ChannelCount,
    sample_rate: SampleRate,
    buffer_secs: usize,
) -> usize {
    let samples_per_sec = (channels.get() as usize).saturating_mul(sample_rate.get() as usize);
    let target_samples = samples_per_sec.saturating_mul(buffer_secs);
    target_samples
        .div_ceil(CHUNK_SAMPLES)
        .max(MIN_BUFFER_CHUNKS)
}

#[tracing::instrument(level = "trace", skip_all)]
fn decode_chunk<S: Source<Item = Sample>>(source: &mut S) -> Vec<Sample> {
    let mut chunk = Vec::with_capacity(CHUNK_SAMPLES);
    for _ in 0..CHUNK_SAMPLES {
        if let Some(sample) = source.next() {
            chunk.push(sample);
        } else {
            break;
        }
    }
    chunk
}

#[tracing::instrument(level = "debug", skip_all)]
fn run_decode_worker<S: Source<Item = Sample> + Send + 'static>(
    mut source: S,
    shared: Arc<BufferShared>,
) {
    loop {
        let seek_req = {
            let mut state = shared.state.lock().unwrap();
            while !state.closed
                && state.pending_seek.is_none()
                && (state.eof || state.chunks.len() >= shared.max_chunks)
            {
                state = shared.not_full.wait(state).unwrap();
            }
            if state.closed {
                return;
            }
            state.pending_seek.take()
        };

        if let Some((pos, reply)) = seek_req {
            let result = source.try_seek(pos);
            if let Err(ref err) = result {
                error!("BufferedSource background seek failed: {:?}", err);
            }
            let _ = reply.send(result);
            let mut state = shared.state.lock().unwrap();
            state.eof = false;
            shared.not_empty.notify_all();
        } else {
            let chunk = decode_chunk(&mut source);
            let mut state = shared.state.lock().unwrap();
            if state.closed {
                return;
            }
            if state.pending_seek.is_none() {
                let reached_eof = chunk.len() < CHUNK_SAMPLES;
                if !chunk.is_empty() {
                    state.chunks.push_back(chunk);
                }
                if reached_eof {
                    state.eof = true;
                }
                shared.not_empty.notify_all();
            }
        }
    }
}

impl BufferedSource {
    /// Creates a [`BufferedSource`] with ~4 seconds of pre-decoded PCM audio.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new<S: Source<Item = Sample> + Send + 'static>(source: S) -> Self {
        Self::with_buffer_seconds(source, DEFAULT_BUFFER_SECONDS)
    }

    /// Creates a [`BufferedSource`] with a configurable buffer target in
    /// seconds.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn with_buffer_seconds<S: Source<Item = Sample> + Send + 'static>(
        source: S,
        buffer_secs: usize,
    ) -> Self {
        let channels = source.channels();
        let sample_rate = source.sample_rate();
        let total_duration = source.total_duration();
        let max_chunks = compute_max_chunks(channels, sample_rate, buffer_secs);

        let shared = Arc::new(BufferShared {
            state: Mutex::new(BufferState {
                chunks: VecDeque::with_capacity(max_chunks),
                eof: false,
                closed: false,
                pending_seek: None,
            }),
            not_empty: Condvar::new(),
            not_full: Condvar::new(),
            max_chunks,
        });

        let worker_shared = Arc::clone(&shared);
        let worker = match ThreadBuilder::new()
            .name("audio-decode-buf".to_string())
            .spawn(move || run_decode_worker(source, worker_shared))
        {
            Ok(handle) => Some(handle),
            Err(err) => {
                error!("Failed to spawn audio decode buffer thread: {:?}", err);
                let mut state = shared.state.lock().unwrap();
                state.eof = true;
                None
            }
        };

        Self {
            shared,
            channels,
            sample_rate,
            total_duration,
            current_chunk: Vec::new(),
            cursor: 0,
            _worker: worker,
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn refill_chunk(&mut self) -> bool {
        let mut state = self.shared.state.lock().unwrap();
        while state.chunks.is_empty() && !state.eof && !state.closed {
            state = self.shared.not_empty.wait(state).unwrap();
        }
        let Some(chunk) = state.chunks.pop_front() else {
            return false;
        };
        self.shared.not_full.notify_one();
        drop(state);
        self.current_chunk = chunk;
        self.cursor = 0;
        true
    }
}

impl Iterator for BufferedSource {
    type Item = Sample;

    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per audio sample on
    // audio rendering thread")
    fn next(&mut self) -> Option<Self::Item> {
        if self.cursor < self.current_chunk.len() {
            let sample = self.current_chunk[self.cursor];
            self.cursor += 1;
            return Some(sample);
        }
        if !self.refill_chunk() {
            return None;
        }
        let sample = self.current_chunk[self.cursor];
        self.cursor += 1;
        Some(sample)
    }
}

impl Source for BufferedSource {
    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio rendering thread")
    fn current_span_len(&self) -> Option<usize> { None }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio rendering thread")
    fn channels(&self) -> ChannelCount { self.channels }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio rendering thread")
    fn sample_rate(&self) -> SampleRate { self.sample_rate }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn total_duration(&self) -> Option<Duration> { self.total_duration }

    #[tracing::instrument(level = "debug", skip_all)]
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.current_chunk.clear();
        self.cursor = 0;

        let (tx, rx) = sync_channel(1);
        {
            let mut state = self.shared.state.lock().unwrap();
            if state.closed {
                return Err(SeekError::NotSupported {
                    underlying_source: "BufferedSource",
                });
            }
            state.chunks.clear();
            state.eof = false;
            state.pending_seek = Some((pos, tx));
            self.shared.not_full.notify_one();
        }

        match rx.recv() {
            Ok(result) => result,
            Err(err) => {
                error!("BufferedSource seek channel closed: {:?}", err);
                Err(SeekError::NotSupported {
                    underlying_source: "BufferedSource",
                })
            }
        }
    }
}

impl Drop for BufferedSource {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().unwrap();
        state.closed = true;
        state.chunks.clear();
        self.shared.not_full.notify_all();
        self.shared.not_empty.notify_all();
    }
}
