use std::{
    f32::consts::FRAC_PI_2,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use extensions_proto::moosync::types::player_event::Event as PlayerEvent;
use rodio::{ChannelCount, SampleRate, Source, source::SeekError};
use tokio::sync::mpsc::UnboundedSender;
use types::subscription::SubscriberList;

use crate::rodio::prefetch::{PlaybackPosition, PrefetchSlot, PrefetchedTrack};

pub struct FadeInSource<S> {
    source: S,
    fade_samples: u64,
    elapsed_samples: u64,
}

impl<S: Source<Item = f32>> FadeInSource<S> {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(source: S, duration: Duration) -> Self {
        let channels = source.channels().get() as u64;
        let sample_rate = source.sample_rate().get() as u64;
        let fade_samples =
            ((duration.as_secs_f64() * sample_rate as f64) as u64).saturating_mul(channels);
        Self {
            source,
            fade_samples,
            elapsed_samples: 0,
        }
    }
}

impl<S: Source<Item = f32>> Iterator for FadeInSource<S> {
    type Item = f32;

    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per audio sample")
    fn next(&mut self) -> Option<Self::Item> {
        let sample = self.source.next()?;
        if self.elapsed_samples >= self.fade_samples || self.fade_samples == 0 {
            return Some(sample);
        }
        let progress = self.elapsed_samples as f32 / self.fade_samples as f32;
        self.elapsed_samples += 1;
        let gain = (progress * FRAC_PI_2).sin();
        Some(sample * gain)
    }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: size_hint on audio thread")
    fn size_hint(&self) -> (usize, Option<usize>) { self.source.size_hint() }
}

impl<S: Source<Item = f32>> Source for FadeInSource<S> {
    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn current_span_len(&self) -> Option<usize> { self.source.current_span_len() }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn channels(&self) -> ChannelCount { self.source.channels() }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn sample_rate(&self) -> SampleRate { self.source.sample_rate() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn total_duration(&self) -> Option<Duration> { self.source.total_duration() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.elapsed_samples = self.fade_samples;
        self.source.try_seek(pos)
    }
}

pub struct FadeOutSource<S> {
    source: S,
    trigger: Arc<AtomicBool>,
    fade_samples: Arc<AtomicU64>,
    faded_samples: u64,
}

impl<S: Source<Item = f32>> FadeOutSource<S> {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(source: S, trigger: Arc<AtomicBool>, fade_samples: Arc<AtomicU64>) -> Self {
        Self {
            source,
            trigger,
            fade_samples,
            faded_samples: 0,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn duration_to_samples(duration: Duration, sample_rate: u32, channels: u16) -> u64 {
        ((duration.as_secs_f64() * sample_rate as f64) as u64).saturating_mul(channels as u64)
    }
}

impl<S: Source<Item = f32>> Iterator for FadeOutSource<S> {
    type Item = f32;

    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per audio sample")
    fn next(&mut self) -> Option<Self::Item> {
        if !self.trigger.load(Ordering::Relaxed) {
            return self.source.next();
        }
        let total = self.fade_samples.load(Ordering::Relaxed);
        if total == 0 || self.faded_samples >= total {
            return None;
        }
        let sample = self.source.next()?;
        let progress = self.faded_samples as f32 / total as f32;
        self.faded_samples += 1;
        let gain = (progress * FRAC_PI_2).cos();
        Some(sample * gain)
    }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: size_hint on audio thread")
    fn size_hint(&self) -> (usize, Option<usize>) { self.source.size_hint() }
}

impl<S: Source<Item = f32>> Source for FadeOutSource<S> {
    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn current_span_len(&self) -> Option<usize> { self.source.current_span_len() }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn channels(&self) -> ChannelCount { self.source.channels() }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn sample_rate(&self) -> SampleRate { self.source.sample_rate() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn total_duration(&self) -> Option<Duration> { self.source.total_duration() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.trigger.store(false, Ordering::Relaxed);
        self.faded_samples = 0;
        self.source.try_seek(pos)
    }
}

/// Gates an appended gapless source on its first sample so cancelled appends
/// yield silence.
pub struct GatedGaplessSource<S> {
    source: Option<S>,
    track_id: u64,
    current_track_id: Arc<AtomicU64>,
    activated: bool,
    channels: ChannelCount,
    sample_rate: SampleRate,
}

impl<S: Source> GatedGaplessSource<S> {
    /// Wraps `source` for `track_id`, used by `commit_gapless_next` before
    /// appending to Rodio.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(source: S, track_id: u64, current_track_id: Arc<AtomicU64>) -> Self {
        let channels = source.channels();
        let sample_rate = source.sample_rate();
        Self {
            source: Some(source),
            track_id,
            current_track_id,
            activated: false,
            channels,
            sample_rate,
        }
    }
}

impl<S: Source> Iterator for GatedGaplessSource<S> {
    type Item = S::Item;

    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per audio sample")
    fn next(&mut self) -> Option<Self::Item> {
        if !self.activated {
            if self.current_track_id.load(Ordering::Acquire) != self.track_id {
                self.source = None;
                return None;
            }
            self.activated = true;
        }
        self.source.as_mut()?.next()
    }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: size_hint on audio thread")
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.source
            .as_ref()
            .map(|s| s.size_hint())
            .unwrap_or((0, Some(0)))
    }
}

impl<S: Source> Source for GatedGaplessSource<S> {
    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn current_span_len(&self) -> Option<usize> {
        self.source.as_ref().and_then(|s| s.current_span_len())
    }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn channels(&self) -> ChannelCount {
        self.source
            .as_ref()
            .map(|s| s.channels())
            .unwrap_or(self.channels)
    }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn sample_rate(&self) -> SampleRate {
        self.source
            .as_ref()
            .map(|s| s.sample_rate())
            .unwrap_or(self.sample_rate)
    }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn total_duration(&self) -> Option<Duration> {
        self.source.as_ref().and_then(|s| s.total_duration())
    }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        match self.source.as_mut() {
            Some(source) => source.try_seek(pos),
            None => Ok(()),
        }
    }
}

/// Atomic crossfade duration handle updated live from `set_config`.
pub(crate) struct CrossfadeConfig {
    duration_ms: AtomicU64,
}

impl CrossfadeConfig {
    /// Creates a crossfade config handle initialized to `duration`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(duration: Duration) -> Self {
        Self {
            duration_ms: AtomicU64::new(duration.as_millis() as u64),
        }
    }

    /// Updates the crossfade duration live from `set_config`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn update(&self, duration: Duration) {
        self.duration_ms
            .store(duration.as_millis() as u64, Ordering::Relaxed);
    }

    /// Returns the configured crossfade duration on the audio thread.
    #[inline]
    // moosync::no_instrument(reason = "hot loop: read on audio thread")
    pub(crate) fn duration(&self) -> Duration {
        Duration::from_millis(self.duration_ms.load(Ordering::Relaxed))
    }
}

struct CrossfadeRequest {
    track: PrefetchedTrack,
    duration: Duration,
}

/// Thread-safe handle allowing `RodioPlayerContext::crossfade_to` to hand a
/// track to `CrossfadeSource`.
#[derive(Default)]
pub(crate) struct CrossfadeControl {
    pending: Mutex<Option<CrossfadeRequest>>,
}

impl CrossfadeControl {
    /// Queues a manual crossfade into `track` over `duration` for the audio
    /// thread to pick up.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn trigger(&self, track: PrefetchedTrack, duration: Duration) {
        *self.pending.lock().unwrap() = Some(CrossfadeRequest { track, duration });
    }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: polled on audio thread")
    fn take(&self) -> Option<CrossfadeRequest> { self.pending.try_lock().ok()?.take() }
}

#[inline]
// moosync::no_instrument(reason = "called on audio thread during crossfade
// setup")
fn duration_to_samples(duration: Duration, sample_rate: u32, channels: u16) -> u64 {
    ((duration.as_secs_f64() * sample_rate as f64) as u64).saturating_mul(channels as u64)
}

/// Mixes equal-power crossfades for both automatic end-of-track transitions and
/// manual skips.
pub(crate) struct CrossfadeSource {
    active: Box<dyn Source<Item = f32> + Send>,
    active_total_samples: Option<u64>,
    active_played_samples: u64,
    active_events_tx: Option<UnboundedSender<PlayerEvent>>,
    fading_out: Option<FadeOutSource<Box<dyn Source<Item = f32> + Send>>>,
    prefetch: Arc<PrefetchSlot>,
    position: Arc<PlaybackPosition>,
    config: Arc<CrossfadeConfig>,
    control: Arc<CrossfadeControl>,
    on_transition: SubscriberList<()>,
    channels: ChannelCount,
    sample_rate: SampleRate,
}

impl CrossfadeSource {
    /// Wraps `active` with shared `prefetch`, `position`, `config`, and
    /// `control` handles.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(
        active: Box<dyn Source<Item = f32> + Send>,
        prefetch: Arc<PrefetchSlot>,
        position: Arc<PlaybackPosition>,
        config: Arc<CrossfadeConfig>,
        control: Arc<CrossfadeControl>,
        on_transition: SubscriberList<()>,
    ) -> Self {
        let channels = active.channels();
        let sample_rate = active.sample_rate();
        let active_total_samples = active
            .total_duration()
            .map(|d| duration_to_samples(d, sample_rate.get(), channels.get()));
        Self {
            active,
            active_total_samples,
            active_played_samples: 0,
            active_events_tx: None,
            fading_out: None,
            prefetch,
            position,
            config,
            control,
            on_transition,
            channels,
            sample_rate,
        }
    }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: checked on audio thread")
    fn is_in_crossfade_window(&self, duration: Duration) -> bool {
        let Some(total) = self.active_total_samples else {
            return false;
        };
        let fade_samples =
            duration_to_samples(duration, self.sample_rate.get(), self.channels.get());
        fade_samples > 0 && total.saturating_sub(self.active_played_samples) <= fade_samples
    }

    #[inline]
    // moosync::no_instrument(reason = "called on audio thread during crossfade
    // transition")
    fn start_crossfade(&mut self, next: PrefetchedTrack, duration: Duration) {
        let out_samples =
            duration_to_samples(duration, self.sample_rate.get(), self.channels.get());
        let incoming_channels = next.source.channels();
        let incoming_rate = next.source.sample_rate();
        let incoming_duration = next.total_duration.or_else(|| next.source.total_duration());
        let incoming: Box<dyn Source<Item = f32> + Send> = if duration.is_zero() {
            next.source
        } else {
            Box::new(FadeInSource::new(next.source, duration))
        };

        let outgoing = std::mem::replace(&mut self.active, incoming);
        if out_samples > 0 {
            self.fading_out = Some(FadeOutSource::new(
                outgoing,
                Arc::new(AtomicBool::new(true)),
                Arc::new(AtomicU64::new(out_samples)),
            ));
        } else {
            self.fading_out = None;
        }

        self.channels = incoming_channels;
        self.sample_rate = incoming_rate;
        self.active_total_samples = incoming_duration
            .map(|d| duration_to_samples(d, incoming_rate.get(), incoming_channels.get()));
        self.active_played_samples = 0;
        self.active_events_tx = Some(next.events_tx);
        self.position
            .reset(incoming_rate.get(), incoming_channels.get());
    }
}

impl Iterator for CrossfadeSource {
    type Item = f32;

    #[inline]
    // moosync::no_instrument(reason = "hot loop: invoked per audio sample")
    fn next(&mut self) -> Option<Self::Item> {
        if let Some(req) = self.control.take() {
            self.start_crossfade(req.track, req.duration);
        } else if self.fading_out.is_none() {
            let duration = self.config.duration();
            if !duration.is_zero()
                && self.is_in_crossfade_window(duration)
                && let Some(next) = self.prefetch.take()
            {
                self.start_crossfade(next, duration);
                self.on_transition.emit(());
            }
        }

        let active_sample = self.active.next();
        let fade_sample = self.fading_out.as_mut().and_then(Iterator::next);
        if fade_sample.is_none() {
            self.fading_out = None;
        }

        match (active_sample, fade_sample) {
            (Some(a), Some(b)) => {
                self.active_played_samples += 1;
                self.position.advance(1);
                Some((a + b).clamp(-1.0, 1.0))
            }
            (Some(a), None) => {
                self.active_played_samples += 1;
                self.position.advance(1);
                Some(a)
            }
            (None, Some(b)) => Some(b),
            (None, None) => {
                if let Some(tx) = self.active_events_tx.take() {
                    let _ = tx.send(PlayerEvent::Ended(String::new()));
                }
                None
            }
        }
    }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: size_hint on audio thread")
    fn size_hint(&self) -> (usize, Option<usize>) { self.active.size_hint() }
}

impl Source for CrossfadeSource {
    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn current_span_len(&self) -> Option<usize> { self.active.current_span_len() }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn channels(&self) -> ChannelCount { self.channels }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn sample_rate(&self) -> SampleRate { self.sample_rate }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn total_duration(&self) -> Option<Duration> { self.active.total_duration() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.fading_out = None;
        self.active.try_seek(pos)?;
        self.active_played_samples =
            duration_to_samples(pos, self.sample_rate.get(), self.channels.get());
        self.position.set_duration(pos);
        Ok(())
    }
}
