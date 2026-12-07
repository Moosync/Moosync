use std::{
    sync::{
        Mutex,
        atomic::{AtomicU16, AtomicU32, AtomicU64, Ordering},
    },
    time::Duration,
};

use extensions_proto::moosync::types::player_event::Event as PlayerEvent;
use rodio::Source;
use tokio::sync::mpsc::UnboundedSender;

/// Decoded audio track ready for zero-latency handoff to gapless or crossfade
/// sources.
pub(crate) struct PrefetchedTrack {
    pub(crate) src_key: String,
    pub(crate) source: Box<dyn Source<Item = f32> + Send>,
    pub(crate) total_duration: Option<Duration>,
    pub(crate) events_tx: UnboundedSender<PlayerEvent>,
}

/// Lock-free sample counter tracking elapsed playback time across in-source
/// transitions.
pub(crate) struct PlaybackPosition {
    samples: AtomicU64,
    sample_rate: AtomicU32,
    channels: AtomicU16,
}

impl PlaybackPosition {
    /// Creates a position tracker initialized to zero for the given stream
    /// format.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(sample_rate: u32, channels: u16) -> Self {
        Self {
            samples: AtomicU64::new(0),
            sample_rate: AtomicU32::new(sample_rate.max(1)),
            channels: AtomicU16::new(channels.max(1)),
        }
    }

    /// Resets elapsed samples to zero and updates the format after a track
    /// transition.
    #[inline]
    // moosync::no_instrument(reason = "called on audio thread during
    // transition")
    pub(crate) fn reset(&self, sample_rate: u32, channels: u16) {
        self.sample_rate
            .store(sample_rate.max(1), Ordering::Relaxed);
        self.channels.store(channels.max(1), Ordering::Relaxed);
        self.samples.store(0, Ordering::Release);
    }

    /// Advances the sample counter by `count` samples on the audio thread.
    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked on audio thread")
    pub(crate) fn advance(&self, count: u64) { self.samples.fetch_add(count, Ordering::Relaxed); }

    /// Sets elapsed samples to match a seek target `pos`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn set_duration(&self, pos: Duration) {
        let rate = self.sample_rate.load(Ordering::Relaxed) as f64;
        let channels = self.channels.load(Ordering::Relaxed) as f64;
        let samples = (pos.as_secs_f64() * rate * channels).round().max(0.0) as u64;
        self.samples.store(samples, Ordering::Release);
    }

    /// Returns the elapsed playback duration for the current track.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn current(&self) -> Duration {
        let samples = self.samples.load(Ordering::Acquire);
        let rate = self.sample_rate.load(Ordering::Relaxed).max(1) as f64;
        let channels = self.channels.load(Ordering::Relaxed).max(1) as f64;
        Duration::from_secs_f64(samples as f64 / (rate * channels))
    }
}

#[derive(Default)]
struct PrefetchSlotInner {
    entry: Option<PrefetchedTrack>,
    generation: u64,
}

/// Shared prefetch handoff written by `RodioPlayerContext` and read by
/// transition sources.
#[derive(Default)]
pub(crate) struct PrefetchSlot {
    inner: Mutex<PrefetchSlotInner>,
}

impl PrefetchSlot {
    /// Snapshots the current generation before starting an async decode in
    /// `prefetch_next`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn generation(&self) -> u64 { self.inner.lock().unwrap().generation }

    /// Stores `track` only if `expected_gen` still matches; returns `false` if
    /// cleared mid-decode.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn store_if_current(&self, expected_gen: u64, track: PrefetchedTrack) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if inner.generation != expected_gen {
            return false;
        }
        inner.entry = Some(track);
        true
    }

    /// Consumes the prefetched track, used by `GaplessSource` at EOF or
    /// `CrossfadeSource` near end.
    #[inline]
    // moosync::no_instrument(reason = "called on audio thread during track
    // transition")
    pub(crate) fn take(&self) -> Option<PrefetchedTrack> {
        let mut inner = self.inner.try_lock().ok()?;
        let track = inner.entry.take()?;
        inner.generation = inner.generation.wrapping_add(1);
        Some(track)
    }

    /// Consumes the prefetched track only if its `src_key` matches `src`, used
    /// on manual skip crossfade.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn take_matching(&self, src: &str) -> Option<PrefetchedTrack> {
        let mut inner = self.inner.lock().unwrap();
        if inner.entry.as_ref().is_some_and(|t| t.src_key == src) {
            inner.generation = inner.generation.wrapping_add(1);
            return inner.entry.take();
        }
        None
    }

    /// Drops any prefetched track and bumps generation so in-flight decodes are
    /// rejected.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn clear(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.generation = inner.generation.wrapping_add(1);
        inner.entry = None;
    }
}
