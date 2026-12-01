use std::{
    f32::consts::FRAC_PI_2,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use rodio::{ChannelCount, SampleRate, Source, source::SeekError};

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
