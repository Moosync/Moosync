use std::{
    num::NonZero,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use rodio::{ChannelCount, SampleRate, Source, source::SeekError};
use tracing_test::traced_test;

use crate::rodio::crossfade::{FadeInSource, FadeOutSource, GatedGaplessSource};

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
