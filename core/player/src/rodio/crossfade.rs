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

use crate::rodio::prefetch::{PrefetchSlot, PrefetchedTrack};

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

struct ActiveTrackProgress {
    total_samples: Option<u64>,
    played_samples: u64,
}

impl ActiveTrackProgress {
    #[tracing::instrument(level = "debug", skip_all)]
    fn for_source(source: &dyn Source<Item = f32>, override_duration: Option<Duration>) -> Self {
        let total_samples = override_duration
            .or_else(|| source.total_duration())
            .map(|d| {
                FadeOutSource::<Box<dyn Source<Item = f32> + Send>>::duration_to_samples(
                    d,
                    source.sample_rate().get(),
                    source.channels().get(),
                )
            });
        Self {
            total_samples,
            played_samples: 0,
        }
    }

    #[inline]
    // moosync::no_instrument(reason = "hot loop: checked on audio thread")
    fn is_in_window(&self, duration: Duration, sample_rate: u32, channels: u16) -> bool {
        let Some(total) = self.total_samples else {
            return false;
        };
        let fade_samples = FadeOutSource::<Box<dyn Source<Item = f32> + Send>>::duration_to_samples(
            duration,
            sample_rate,
            channels,
        );
        fade_samples > 0 && total.saturating_sub(self.played_samples) <= fade_samples
    }
}

/// Mixes equal-power crossfades for both automatic end-of-track transitions and
/// manual skips.
pub(crate) struct CrossfadeSource {
    active: Box<dyn Source<Item = f32> + Send>,
    progress: ActiveTrackProgress,
    active_events_tx: Option<UnboundedSender<PlayerEvent>>,
    fading_out: Option<FadeOutSource<Box<dyn Source<Item = f32> + Send>>>,
    prefetch: Arc<PrefetchSlot>,
    control: Arc<CrossfadeControl>,
}

impl CrossfadeSource {
    /// Wraps `active` with shared `prefetch` and `control` handles.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(
        active: Box<dyn Source<Item = f32> + Send>,
        prefetch: Arc<PrefetchSlot>,
        control: Arc<CrossfadeControl>,
    ) -> Self {
        let progress = ActiveTrackProgress::for_source(active.as_ref(), None);
        Self {
            active,
            progress,
            active_events_tx: None,
            fading_out: None,
            prefetch,
            control,
        }
    }

    #[inline]
    // moosync::no_instrument(reason = "called on audio thread during crossfade
    // transition")
    fn start_crossfade(&mut self, next: PrefetchedTrack, duration: Duration) {
        let out_samples = FadeOutSource::<Box<dyn Source<Item = f32> + Send>>::duration_to_samples(
            duration,
            self.active.sample_rate().get(),
            self.active.channels().get(),
        );
        let incoming: Box<dyn Source<Item = f32> + Send> = if duration.is_zero() {
            next.source
        } else {
            Box::new(FadeInSource::new(next.source, duration))
        };
        let progress = ActiveTrackProgress::for_source(incoming.as_ref(), next.total_duration);
        let outgoing = std::mem::replace(&mut self.active, incoming);
        self.fading_out = (out_samples > 0).then(|| {
            FadeOutSource::new(
                outgoing,
                Arc::new(AtomicBool::new(true)),
                Arc::new(AtomicU64::new(out_samples)),
            )
        });
        self.progress = progress;
        self.active_events_tx = Some(next.events_tx);
        self.prefetch.position.reset(
            self.active.sample_rate().get(),
            self.active.channels().get(),
        );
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
            let duration = self.prefetch.config.crossfade_duration();
            if !duration.is_zero()
                && self.progress.is_in_window(
                    duration,
                    self.active.sample_rate().get(),
                    self.active.channels().get(),
                )
                && let Some(next) = self.prefetch.take()
            {
                self.start_crossfade(next, duration);
                self.prefetch.on_transition.emit(());
            }
        }

        let active_sample = self.active.next();
        let fade_sample = self.fading_out.as_mut().and_then(Iterator::next);
        if fade_sample.is_none() {
            self.fading_out = None;
        }

        match (active_sample, fade_sample) {
            (Some(a), Some(b)) => {
                self.progress.played_samples += 1;
                self.prefetch.position.advance(1);
                Some((a + b).clamp(-1.0, 1.0))
            }
            (Some(a), None) => {
                self.progress.played_samples += 1;
                self.prefetch.position.advance(1);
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
    fn channels(&self) -> ChannelCount { self.active.channels() }

    #[inline]
    // moosync::no_instrument(reason = "trivial getter called frequently on
    // audio thread")
    fn sample_rate(&self) -> SampleRate { self.active.sample_rate() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn total_duration(&self) -> Option<Duration> { self.active.total_duration() }

    #[inline]
    #[tracing::instrument(level = "debug", skip_all)]
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.fading_out = None;
        self.active.try_seek(pos)?;
        self.progress.played_samples =
            FadeOutSource::<Box<dyn Source<Item = f32> + Send>>::duration_to_samples(
                pos,
                self.active.sample_rate().get(),
                self.active.channels().get(),
            );
        self.prefetch.position.set_duration(pos);
        Ok(())
    }
}
