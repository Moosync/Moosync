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

use crate::rodio::crossfade::{FadeInSource, FadeOutSource};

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
