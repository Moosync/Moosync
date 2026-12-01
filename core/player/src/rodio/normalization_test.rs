use std::{f32::consts::PI, num::NonZero, sync::Arc, time::Duration};

use rodio::{ChannelCount, SampleRate, Source, source::SeekError};
use tracing_test::traced_test;

use crate::rodio::{
    decoder::ReplayGainInfo,
    normalization::{
        NormalizationConfigHandle, NormalizedSource, compute_replaygain_linear, db_to_linear,
        soft_clip,
    },
};

struct SineSource {
    sample_rate: u32,
    channels: u16,
    freq: f32,
    amplitude: f32,
    total_samples: usize,
    idx: usize,
}

impl SineSource {
    fn new(sample_rate: u32, channels: u16, amplitude: f32, duration: Duration) -> Self {
        let total_samples =
            (duration.as_secs_f32() * sample_rate as f32) as usize * channels as usize;
        Self {
            sample_rate,
            channels,
            freq: 1000.0,
            amplitude,
            total_samples,
            idx: 0,
        }
    }
}

impl Iterator for SineSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        if self.idx >= self.total_samples {
            return None;
        }
        let frame = self.idx / self.channels as usize;
        let t = frame as f32 / self.sample_rate as f32;
        self.idx += 1;
        Some(self.amplitude * (2.0 * PI * self.freq * t).sin())
    }
}

impl Source for SineSource {
    fn current_span_len(&self) -> Option<usize> { None }
    fn channels(&self) -> ChannelCount { NonZero::new(self.channels).unwrap() }
    fn sample_rate(&self) -> SampleRate { NonZero::new(self.sample_rate).unwrap() }
    fn total_duration(&self) -> Option<Duration> {
        Some(Duration::from_secs_f32(
            self.total_samples as f32 / (self.sample_rate as f32 * self.channels as f32),
        ))
    }
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.idx = (pos.as_secs_f32() * self.sample_rate as f32) as usize * self.channels as usize;
        Ok(())
    }
}

#[test]
#[traced_test]
fn test_replaygain_computation_and_peak_clamping() {
    let info = ReplayGainInfo {
        track_gain_db: Some(6.0),
        track_peak: Some(0.5),
    };

    let gain = compute_replaygain_linear(info, -14.0);

    assert!((gain - 2.0).abs() < 1e-4);
}

#[test]
#[traced_test]
fn test_soft_clip_bounds_above_threshold() {
    let low = soft_clip(0.5);
    let high = soft_clip(2.5);

    assert!((low - 0.5).abs() < 1e-6);
    assert!(high > 0.89 && high <= 1.0);
}

#[test]
#[traced_test]
fn test_realtime_ebur128_boosts_quiet_signal() {
    let config = Arc::new(NormalizationConfigHandle::new(true, -14.0));
    let source = SineSource::new(48000, 2, 0.05, Duration::from_secs(2));
    let norm = NormalizedSource::new(source, None, config);

    let samples: Vec<f32> = norm.collect();
    let tail_rms = {
        let tail = &samples[samples.len() - 4800..];
        (tail.iter().map(|s| s * s).sum::<f32>() / tail.len() as f32).sqrt()
    };
    let input_rms = 0.05 / 2.0_f32.sqrt();

    assert!(tail_rms > input_rms * 1.5);
    assert!(samples.iter().all(|s| s.abs() <= 1.0));
}

#[test]
#[traced_test]
fn test_normalization_bypass_when_disabled() {
    let config = Arc::new(NormalizationConfigHandle::new(false, -14.0));
    let source = SineSource::new(48000, 2, 0.2, Duration::from_millis(200));
    let norm = NormalizedSource::new(
        source,
        Some(ReplayGainInfo {
            track_gain_db: Some(-6.0),
            track_peak: None,
        }),
        config,
    );

    let out: Vec<f32> = norm.collect();
    let raw: Vec<f32> = SineSource::new(48000, 2, 0.2, Duration::from_millis(200)).collect();

    assert_eq!(out.len(), raw.len());
    assert!((out[100] - raw[100]).abs() < 1e-6);
    assert!((db_to_linear(-6.0) - 0.501_187_2).abs() < 1e-4);
}
