use std::{
    num::NonZero,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use rodio::{ChannelCount, SampleRate, Source, source::SeekError};
use tokio::sync::mpsc::unbounded_channel;
use tracing_test::traced_test;
use types::subscription::SubscriberList;

use crate::rodio::{
    crossfade::{
        CrossfadeConfig, CrossfadeControl, CrossfadeSource, FadeInSource, FadeOutSource,
        GatedGaplessSource,
    },
    prefetch::{PlaybackPosition, PrefetchSlot, PrefetchedTrack},
};

struct ConstantSource {
    sample_rate: u32,
    channels: u16,
    remaining: usize,
}

impl ConstantSource {
    fn new(sample_rate: u32, channels: u16, remaining: usize) -> Self {
        Self {
            sample_rate,
            channels,
            remaining,
        }
    }
}

impl Iterator for ConstantSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        self.remaining -= 1;
        Some(1.0)
    }
}

impl Source for ConstantSource {
    fn current_span_len(&self) -> Option<usize> { None }
    fn channels(&self) -> ChannelCount { NonZero::new(self.channels).unwrap() }
    fn sample_rate(&self) -> SampleRate { NonZero::new(self.sample_rate).unwrap() }
    fn total_duration(&self) -> Option<Duration> { Some(Duration::from_secs(10)) }
    fn try_seek(&mut self, _pos: Duration) -> Result<(), SeekError> { Ok(()) }
}

#[test]
#[traced_test]
fn test_equal_power_crossfade_curve() {
    let sample_rate = 1000;
    let channels = 1;
    let fade_dur = Duration::from_millis(100);
    let trigger = Arc::new(AtomicBool::new(true));
    let fade_samples = Arc::new(AtomicU64::new(
        FadeOutSource::<ConstantSource>::duration_to_samples(fade_dur, sample_rate, channels),
    ));

    let fade_in = FadeInSource::new(ConstantSource::new(sample_rate, channels, 200), fade_dur);
    let fade_out = FadeOutSource::new(
        ConstantSource::new(sample_rate, channels, 200),
        trigger,
        fade_samples,
    );

    let in_samples: Vec<f32> = fade_in.take(100).collect();
    let out_samples: Vec<f32> = fade_out.collect();

    assert_eq!(out_samples.len(), 100);
    for (a, b) in in_samples.iter().zip(out_samples.iter()) {
        assert!((a * a + b * b - 1.0).abs() < 1e-4);
    }
}

#[test]
#[traced_test]
fn test_fade_out_passes_through_until_triggered() {
    let trigger = Arc::new(AtomicBool::new(false));
    let fade_samples = Arc::new(AtomicU64::new(10));
    let mut source = FadeOutSource::new(
        ConstantSource::new(1000, 1, 50),
        trigger.clone(),
        fade_samples,
    );

    let first_five: Vec<f32> = (&mut source).take(5).collect();
    assert!(first_five.iter().all(|s| (*s - 1.0).abs() < 1e-6));

    trigger.store(true, Ordering::Relaxed);
    let faded: Vec<f32> = source.collect();
    assert_eq!(faded.len(), 10);
    assert!(faded[9] < faded[0]);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_gated_gapless_source_yields_nothing_when_cancelled() {
    let current_track_id = Arc::new(AtomicU64::new(1));
    let source = GatedGaplessSource::new(
        ConstantSource::new(1000, 1, 20),
        2,
        Arc::clone(&current_track_id),
    );

    let samples: Vec<f32> = source.collect();

    assert!(samples.is_empty());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_gated_gapless_source_stays_active_after_activation() {
    let current_track_id = Arc::new(AtomicU64::new(2));
    let mut source = GatedGaplessSource::new(
        ConstantSource::new(1000, 1, 10),
        2,
        Arc::clone(&current_track_id),
    );

    let first_three: Vec<f32> = (&mut source).take(3).collect();
    current_track_id.store(3, Ordering::SeqCst);
    let rest: Vec<f32> = source.collect();

    assert_eq!(first_three.len(), 3);
    assert_eq!(rest.len(), 7);
}

struct TimedSource {
    sample_rate: u32,
    total: usize,
    remaining: usize,
}

impl TimedSource {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(sample_rate: u32, total: usize) -> Self {
        Self {
            sample_rate,
            total,
            remaining: total,
        }
    }
}

impl Iterator for TimedSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        self.remaining -= 1;
        Some(0.5)
    }
}

impl Source for TimedSource {
    fn current_span_len(&self) -> Option<usize> { None }
    fn channels(&self) -> ChannelCount { NonZero::new(1).unwrap() }
    fn sample_rate(&self) -> SampleRate { NonZero::new(self.sample_rate).unwrap() }
    fn total_duration(&self) -> Option<Duration> {
        Some(Duration::from_secs_f64(
            self.total as f64 / self.sample_rate as f64,
        ))
    }
    fn try_seek(&mut self, _pos: Duration) -> Result<(), SeekError> { Ok(()) }
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_crossfade_source_auto_transitions_from_prefetch_slot() {
    let prefetch = Arc::new(PrefetchSlot::default());
    let position = Arc::new(PlaybackPosition::new(1000, 1));
    let config = Arc::new(CrossfadeConfig::new(Duration::from_millis(20)));
    let control = Arc::new(CrossfadeControl::default());
    let on_transition = SubscriberList::new();
    let transitions = Arc::new(AtomicUsize::new(0));
    let transitions_clone = Arc::clone(&transitions);
    on_transition.listen(move |()| {
        transitions_clone.fetch_add(1, Ordering::SeqCst);
    });
    let (tx, _rx) = unbounded_channel();
    let generation = prefetch.generation();
    prefetch.store_if_current(
        generation,
        PrefetchedTrack {
            src_key: "next".to_string(),
            source: Box::new(TimedSource::new(1000, 50)),
            total_duration: Some(Duration::from_millis(50)),
            events_tx: tx,
        },
    );
    let source = CrossfadeSource::new(
        Box::new(TimedSource::new(1000, 60)),
        prefetch,
        Arc::clone(&position),
        config,
        control,
        on_transition,
    );

    let samples: Vec<f32> = source.collect();

    assert_eq!(transitions.load(Ordering::SeqCst), 1);
    assert_eq!(samples.len(), 90);
    assert_eq!(position.current(), Duration::from_millis(50));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_crossfade_source_manual_trigger_and_seek_clears_fade_out() {
    let prefetch = Arc::new(PrefetchSlot::default());
    let position = Arc::new(PlaybackPosition::new(1000, 1));
    let config = Arc::new(CrossfadeConfig::new(Duration::ZERO));
    config.update(Duration::from_millis(20));
    let control = Arc::new(CrossfadeControl::default());
    let mut source = CrossfadeSource::new(
        Box::new(TimedSource::new(1000, 100)),
        prefetch,
        Arc::clone(&position),
        config,
        Arc::clone(&control),
        SubscriberList::new(),
    );
    let _ = (&mut source).take(10).collect::<Vec<_>>();
    let (tx, _rx) = unbounded_channel();
    control.trigger(
        PrefetchedTrack {
            src_key: "manual".to_string(),
            source: Box::new(TimedSource::new(1000, 40)),
            total_duration: Some(Duration::from_millis(40)),
            events_tx: tx,
        },
        Duration::from_millis(10),
    );

    let overlap: Vec<f32> = (&mut source).take(5).collect();
    assert!(source.try_seek(Duration::from_millis(15)).is_ok());
    let after_seek = position.current();

    assert_eq!(overlap.len(), 5);
    assert!(overlap[2] > 0.5);
    assert_eq!(after_seek, Duration::from_millis(15));
}
