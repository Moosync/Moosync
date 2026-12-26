use std::{num::NonZero, time::Duration};

use rodio::{ChannelCount, Sample, SampleRate, Source, source::SeekError};

use super::buffered::BufferedSource;

struct SyntheticSource {
    samples: Vec<Sample>,
    cursor: usize,
    channels: ChannelCount,
    sample_rate: SampleRate,
}

impl SyntheticSource {
    fn new(len: usize, channels: u16, sample_rate: u32) -> Self {
        let samples = (0..len).map(|i| i as f32).collect();
        Self {
            samples,
            cursor: 0,
            channels: NonZero::new(channels).unwrap(),
            sample_rate: NonZero::new(sample_rate).unwrap(),
        }
    }
}

impl Iterator for SyntheticSource {
    type Item = Sample;

    fn next(&mut self) -> Option<Self::Item> {
        let sample = *self.samples.get(self.cursor)?;
        self.cursor += 1;
        Some(sample)
    }
}

impl Source for SyntheticSource {
    fn current_span_len(&self) -> Option<usize> { None }

    fn channels(&self) -> ChannelCount { self.channels }

    fn sample_rate(&self) -> SampleRate { self.sample_rate }

    fn total_duration(&self) -> Option<Duration> {
        let frames = self.samples.len() as u64 / self.channels.get() as u64;
        Some(Duration::from_secs_f64(
            frames as f64 / self.sample_rate.get() as f64,
        ))
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        let frame = (pos.as_secs_f64() * self.sample_rate.get() as f64).round() as usize;
        let idx = frame.saturating_mul(self.channels.get() as usize);
        self.cursor = idx.min(self.samples.len());
        Ok(())
    }
}

#[test]
fn test_buffered_source_streams_all_samples_in_order() {
    let sample_count = 20_000;
    let source = SyntheticSource::new(sample_count, 2, 48_000);

    let buffered = BufferedSource::with_buffer_seconds(source, 1);
    let collected: Vec<Sample> = buffered.collect();

    assert_eq!(collected.len(), sample_count);
    assert_eq!(collected[0], 0.0);
    assert_eq!(collected[sample_count - 1], (sample_count - 1) as f32);
}

#[test]
fn test_buffered_source_try_seek_flushes_old_chunks_and_seeks() {
    let source = SyntheticSource::new(96_000, 2, 48_000);
    let mut buffered = BufferedSource::with_buffer_seconds(source, 1);
    let first = buffered.next();

    let seek_res = buffered.try_seek(Duration::from_millis(500));
    let after_seek = buffered.next();

    assert_eq!(first, Some(0.0));
    assert!(seek_res.is_ok());
    assert_eq!(after_seek, Some(48_000.0));
}

#[test]
fn test_buffered_source_preserves_metadata() {
    let source = SyntheticSource::new(96_000, 2, 48_000);

    let buffered = BufferedSource::new(source);

    assert_eq!(buffered.channels().get(), 2);
    assert_eq!(buffered.sample_rate().get(), 48_000);
    assert_eq!(buffered.total_duration(), Some(Duration::from_secs(1)));
}
